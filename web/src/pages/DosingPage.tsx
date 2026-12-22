import * as React from "react";
import {
  AlertTriangle,
  Beaker,
  CheckCircle2,
  Droplet,
  FlaskConical,
  Gauge,
  OctagonX,
  Play,
  Plus,
  Power,
  RefreshCw,
  Save,
  ShieldCheck,
  Waves,
  Wrench,
} from "lucide-react";
import { DosingPumpDialog, PumpSetupBadge, pumpGaps } from "@/components/DosingPumpDialog";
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
  InspectorTrendChart,
  MetricInspector,
  RangeBandGraphic,
  TAPPABLE_CARD_CLS,
  TapHint,
} from "@/components/ui/metric-inspector";
import { Progress, TabsList } from "@/components/ui/progress";
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import type {
  DosingPump,
  HardwareMapping,
  ManifoldConfig,
  OverviewResponse,
  TwoPointCalibration,
} from "@/lib/types";
import { LIVE_MAPPING_NOTE, changedOnly, cn, fmtDateTime } from "@/lib/utils";

interface DosingPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

function bandBadge(
  value: number | null,
  min: number,
  max: number,
): { label: string; variant: "success" | "destructive" | "warning" } {
  if (value === null) return { label: "No reading", variant: "warning" };
  return value >= min && value <= max
    ? { label: "In Band", variant: "success" }
    : { label: "Out of Band (CS-808)", variant: "destructive" };
}

export function DosingPage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: DosingPageProps) {
  const bundle =
    overview.rooms.find((b) => b.room.id === selectedRoomId) ??
    overview.rooms[0];

  const [tab, setTab] = React.useState("tank");
  const [dosePump, setDosePump] = React.useState<DosingPump | null>(null);
  const [doseMl, setDoseMl] = React.useState(150);
  const [benchBypass, setBenchBypass] = React.useState(false);
  const [running, setRunning] = React.useState(false);
  const [seqBusy, setSeqBusy] = React.useState<string | null>(null);
  const [flushZoneId, setFlushZoneId] = React.useState<number>(1);
  const [batchStage, setBatchStage] = React.useState<string>("Flower");

  // Manifold & Solenoid Entity Config Drafts
  const [hwDraft, setHwDraft] = React.useState<HardwareMapping | null>(null);
  const [manifoldDraft, setManifoldDraft] = React.useState<ManifoldConfig | null>(null);
  const [zoneValvesDraft, setZoneValvesDraft] = React.useState<
    Record<number, { valve: string; flush: string }>
  >({});
  const [savingManifold, setSavingManifold] = React.useState(false);

  // In-situ Inspector State (every tank/feed/pump card is tappable!)
  const [inspector, setInspector] = React.useState<
    | null
    | { kind: "tank" }
    | { kind: "ec" }
    | { kind: "ph" }
    | { kind: "pump"; pump: DosingPump }
  >(null);
  const [editTankMin, setEditTankMin] = React.useState(15);
  const [editEcMin, setEditEcMin] = React.useState(1.8);
  const [editEcMax, setEditEcMax] = React.useState(3.4);
  const [editPhMin, setEditPhMin] = React.useState(5.5);
  const [editPhMax, setEditPhMax] = React.useState(6.3);
  const [savingBand, setSavingBand] = React.useState(false);

  // 2-Point Calibration State
  const [calProbe, setCalProbe] = React.useState<"ph" | "ec">("ph");
  const [lowRef, setLowRef] = React.useState(4.01);
  const [lowMeas, setLowMeas] = React.useState(4.08);
  const [highRef, setHighRef] = React.useState(7.0);
  const [highMeas, setHighMeas] = React.useState(7.05);
  const [calResult, setCalResult] = React.useState<TwoPointCalibration | null>(
    null,
  );

  const [pumpSetup, setPumpSetup] = React.useState<{ pump: DosingPump | null } | null>(null);
  // Pump Catch-Test State
  const [calPumpId, setCalPumpId] = React.useState("");
  const [catchMl, setCatchMl] = React.useState(150);
  const [catchSec, setCatchSec] = React.useState(60);

  React.useEffect(() => {
    if (!bundle) return;
    if (bundle.dosing_pumps[0] && !calPumpId) {
      setCalPumpId(bundle.dosing_pumps[0].id);
    }
    if (bundle.zones[0]) {
      setFlushZoneId(bundle.zones[0].id);
    }
    setBatchStage(bundle.room.manifold?.batch_recipe_stage ?? "Flower");
    setHwDraft(structuredClone(bundle.room.hardware));
    setManifoldDraft(
      structuredClone(
        bundle.room.manifold ?? {
          mix_min_watts: 100,
          recirc_premix_s: 120,
          stabilize_between_pumps_s: 90,
          recirc_postmix_s: 300,
          flush_duration_s: 15,
          fill_timeout_min: 15,
          manifold_max_run_min: 30,
          auto_refill_enabled: false,
          auto_ph_correct_enabled: true,
          ph_target_low: 5.8,
          ph_target_high: 6.2,
          ec_min_for_ph_correct: 2.5,
          double_dose_max_ec: 2.0,
          max_ph_attempts: 5,
          batch_recipe_stage: "Flower",
          ultrasonic_full_mm: 50,
          ultrasonic_empty_mm: 800,
        },
      ),
    );
    const zMap: Record<number, { valve: string; flush: string }> = {};
    for (const z of bundle.zones) {
      zMap[z.id] = {
        valve: z.valve_entity ?? "",
        flush: z.flush_valve_entity ?? "",
      };
    }
    setZoneValvesDraft(zMap);
  }, [bundle?.room.id]);

  if (!bundle) return null;
  const { room, dosing_pumps, zones } = bundle;
  const dailyRoomL = Math.max(
    1,
    zones.reduce((sum, z) => sum + z.live.daily_vol_l, 0),
  );
  const usableTankL =
    room.env.tank_litres === null
      ? null
      : Math.max(0, room.env.tank_litres - (room.tank_min_pct / 100) * room.env.tank_capacity_l);
  const daysUntilCutoff =
    usableTankL === null ? null : Number((usableTankL / dailyRoomL).toFixed(1));
  const feedEcBadge = bandBadge(room.env.feed_ec, room.feed_ec_min, room.feed_ec_max);
  const feedPhBadge = bandBadge(room.env.feed_ph, room.feed_ph_min, room.feed_ph_max);

  function openInspector(
    next: { kind: "tank" } | { kind: "ec" } | { kind: "ph" } | { kind: "pump"; pump: DosingPump },
  ) {
    setEditTankMin(room.tank_min_pct);
    setEditEcMin(room.feed_ec_min);
    setEditEcMax(room.feed_ec_max);
    setEditPhMin(room.feed_ph_min);
    setEditPhMax(room.feed_ph_max);
    setInspector(next);
  }

  async function saveRoomSafetyPatch(
    patch: Partial<
      Pick<
        typeof room,
        "tank_min_pct" | "feed_ec_min" | "feed_ec_max" | "feed_ph_min" | "feed_ph_max"
      >
    >,
    msg: string,
  ) {
    setSavingBand(true);
    try {
      await api.patchRoom(room.id, patch);
      onNotify(msg);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to save room settings");
    } finally {
      setSavingBand(false);
    }
  }

  async function confirmDose() {
    if (!dosePump) return;
    setRunning(true);
    try {
      await api.runDose(room.id, dosePump.id, doseMl, benchBypass);
      onNotify(
        benchBypass
          ? `Bench-calibrated ${doseMl} mL via ${dosePump.name}`
          : `Sequenced dose complete: ${doseMl} mL via ${dosePump.name} (recirc + pump verified)`,
      );
      setDosePump(null);
      setBenchBypass(false);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Dose failed");
    } finally {
      setRunning(false);
    }
  }

  async function triggerSequence(
    action:
      | "batch_refill"
      | "recirculate"
      | "flush_mainline"
      | "flush_table"
      | "drain_waste"
      | "all_off",
    opts?: { zone_id?: number; duration_s?: number; skip_fill?: boolean },
  ) {
    setSeqBusy(action);
    try {
      if (action === "batch_refill" && manifoldDraft && batchStage !== room.manifold?.batch_recipe_stage) {
        await api.patchRoom(room.id, {
          manifold: { ...manifoldDraft, batch_recipe_stage: batchStage },
        });
      }
      await api.runManifoldSequence(room.id, { action, ...opts });
      onNotify(
        action === "all_off"
          ? "All pumps & solenoids switched OFF"
          : `Completed manifold sequence: ${action.replace("_", " ")}`,
      );
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Manifold sequence blocked");
    } finally {
      setSeqBusy(null);
    }
  }

  async function handleSolenoidToggle(solenoid: string, on: boolean, zone_id?: number) {
    try {
      await api.toggleSolenoid(room.id, { solenoid, on, zone_id });
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Solenoid interlock blocked command");
    }
  }

  async function handlePrimeToggle(pump: DosingPump) {
    try {
      const next = !pump.prime_active;
      await api.setPumpPrime(room.id, { pump_id: pump.id, active: next });
      onNotify(`${pump.name} prime ${next ? "ON" : "OFF"}`);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Prime toggle failed");
    }
  }

  async function handleKillAllPrimes() {
    try {
      await api.setPumpPrime(room.id, { active: false });
      onNotify("Stopped all dosing pump primes");
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Kill primes failed");
    }
  }

  async function saveManifoldConfig(e: React.FormEvent) {
    e.preventDefault();
    if (!hwDraft || !manifoldDraft) return;
    setSavingManifold(true);
    try {
      await api.patchRoom(room.id, {
        hardware: changedOnly(room.hardware, hwDraft),
        manifold: manifoldDraft,
      });
      const wanted = zones.flatMap((z) => {
        const zd = zoneValvesDraft[z.id];
        const now = { valve_entity: z.valve_entity, flush_valve_entity: z.flush_valve_entity ?? null };
        const change = changedOnly(now, {
          valve_entity: zd?.valve ?? now.valve_entity,
          flush_valve_entity: zd?.flush ?? now.flush_valve_entity,
        });
        return Object.keys(change).length > 0 ? [{ z, change }] : [];
      });
      // A valve has one zone at a time, so one that moves is first taken off the zone it leaves.
      const moving = new Set(wanted.flatMap(({ change }) => Object.values(change)));
      for (const { z, change } of wanted) {
        const off = Object.fromEntries(
          (Object.keys(change) as (keyof typeof change)[])
            .filter((k) => z[k] && moving.has(z[k] ?? null))
            .map((k) => [k, null]),
        );
        if (Object.keys(off).length > 0) await api.patchZoneControls(room.id, z.id, off);
      }
      for (const { z, change } of wanted) await api.patchZoneControls(room.id, z.id, change);
      onNotify("Saved hydraulic solenoid mappings & sequence timings");
      onRefresh();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to save manifold config");
    } finally {
      setSavingManifold(false);
    }
  }

  async function submitFeedCal(e: React.FormEvent) {
    e.preventDefault();
    try {
      const res = await api.calibrateFeed(room.id, {
        probe: calProbe,
        low_reference: lowRef,
        low_measured: lowMeas,
        high_reference: highRef,
        high_measured: highMeas,
      });
      setCalResult(res.calibration);
      onNotify(
        res.saved
          ? `Saved 2-point ${calProbe.toUpperCase()} calibration`
          : "Calibration slope out of healthy range — not saved",
      );
      onRefresh();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Calibration failed");
    }
  }

  async function submitPumpCal(e: React.FormEvent) {
    e.preventDefault();
    if (!calPumpId) return;
    try {
      const res = await api.calibratePump(room.id, calPumpId, catchMl, catchSec);
      onNotify(
        `Saved pump flow calibration: ${res.calibrated_ml_per_s} mL/s`,
      );
      onRefresh();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Pump calibration failed");
    }
  }

  const mState = room.manifold_state;
  const mCfg = room.manifold;
  const anyPriming = dosing_pumps.some((p) => p.prime_active);

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">
            Dosing, Tank &amp; Solenoids · {room.name}
          </h1>
          <p className="text-sm text-muted-foreground">
            Interlocked hydraulic manifold sequences, batch tank dosing, solenoid mapping, and calibration.
          </p>
        </div>
        <TabsList
          value={tab}
          onChange={setTab}
          items={[
            { value: "tank", label: "Tank & Dosing" },
            { value: "solenoids", label: "Solenoids & Sequence" },
            { value: "cal", label: "Calibration" },
          ]}
        />
      </div>

      {mState?.leak_detected && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-destructive/50 bg-destructive/15 px-4 py-3 text-sm">
          <div className="flex items-center gap-2 text-destructive font-medium">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            <span>
              ACTIVE SUMP WATER LEAK DETECTED (CS-321) — All pumps &amp; solenoids locked OFF.
            </span>
          </div>
          <Button
            size="sm"
            variant="outline"
            onClick={async () => {
              await api.setSumpLeak(room.id, false);
              onNotify("Cleared sump leak flag (clear fault latch in Overview if ready)");
              onRefresh();
            }}
          >
            Mark Sump Dry
          </Button>
        </div>
      )}

      {tab === "tank" ? (
        <>
          <div className="grid gap-4 sm:grid-cols-3">
            <Card
              role="button"
              tabIndex={0}
              onClick={() => openInspector({ kind: "tank" })}
              onKeyDown={(e) => e.key === "Enter" && openInspector({ kind: "tank" })}
              className={`group ${TAPPABLE_CARD_CLS}`}
            >
              <CardContent className="p-5 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    Feed Reservoir Level
                  </span>
                  <div className="flex items-center gap-1.5">
                    <Gauge className="h-4 w-4 text-muted-foreground" />
                    <TapHint />
                  </div>
                </div>
                <div className="text-2xl font-semibold tabular-nums">
                  {room.env.tank_level_pct?.toFixed(0) ?? "—"}%
                  <span className="ml-2 text-sm font-normal text-muted-foreground">
                    ({room.env.tank_litres?.toFixed(0) ?? "—"} /{" "}
                    {room.env.tank_capacity_l} L)
                  </span>
                </div>
                <Progress value={room.env.tank_level_pct ?? 0} />
                <div className="flex items-center justify-between text-xs text-muted-foreground tabular-nums">
                  <span>Cutoff: {room.tank_min_pct}% (CS-901)</span>
                  <span className="text-foreground/80">{daysUntilCutoff === null ? "Level unknown" : `~${daysUntilCutoff}d left`}</span>
                </div>
                {mState?.tank_last_filled && (
                  <p className="text-[11px] text-muted-foreground tabular-nums">
                    Last filled: {fmtDateTime(mState.tank_last_filled)}
                    {room.env.feed_water_temp_c != null ? ` · ${room.env.feed_water_temp_c.toFixed(1)}°C` : ""}
                  </p>
                )}
              </CardContent>
            </Card>

            <Card
              role="button"
              tabIndex={0}
              onClick={() => openInspector({ kind: "ec" })}
              onKeyDown={(e) => e.key === "Enter" && openInspector({ kind: "ec" })}
              className={`group ${TAPPABLE_CARD_CLS}`}
            >
              <CardContent className="p-5 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    Feed EC
                  </span>
                  <div className="flex items-center gap-1.5">
                    <FlaskConical className="h-4 w-4 text-sky-500" />
                    <TapHint />
                  </div>
                </div>
                <div className="text-2xl font-semibold tabular-nums">
                  {room.env.feed_ec?.toFixed(2) ?? "—"} mS/cm
                </div>
                <p className="text-xs text-muted-foreground tabular-nums">
                  Allowed band: {room.feed_ec_min.toFixed(1)} –{" "}
                  {room.feed_ec_max.toFixed(1)} mS/cm · Tap for graph & band
                </p>
              </CardContent>
            </Card>

            <Card
              role="button"
              tabIndex={0}
              onClick={() => openInspector({ kind: "ph" })}
              onKeyDown={(e) => e.key === "Enter" && openInspector({ kind: "ph" })}
              className={`group ${TAPPABLE_CARD_CLS}`}
            >
              <CardContent className="p-5 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    Feed pH
                  </span>
                  <div className="flex items-center gap-1.5">
                    <Beaker className="h-4 w-4 text-emerald-500" />
                    <TapHint />
                  </div>
                </div>
                <div className="text-2xl font-semibold tabular-nums">
                  {room.env.feed_ph?.toFixed(2) ?? "—"} pH
                </div>
                <p className="text-xs text-muted-foreground tabular-nums">
                  Allowed band: {room.feed_ph_min.toFixed(1)} –{" "}
                  {room.feed_ph_max.toFixed(1)} pH · Tap for graph & band
                </p>
              </CardContent>
            </Card>
          </div>

          {/* Live Hydraulic Manifold & Sequenced Operations Card */}
          <Card>
            <CardHeader className="pb-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <CardTitle className="text-base flex items-center gap-2">
                    <Waves className="h-4 w-4 text-sky-500" />
                    Hydraulic Manifold &amp; Batch Sequencer
                  </CardTitle>
                  <CardDescription>
                    Every dose enforces: Isolate Mainline/Tables → Open Recirc → Pump Power (&gt;{mCfg?.mix_min_watts ?? 100} W) → Pre-Mix → Dose → Post-Mix → Reverse Off.
                  </CardDescription>
                </div>
                <div className="flex items-center gap-1.5">
                  <Badge variant={mState?.leak_detected ? "destructive" : "success"}>
                    Sump: {mState?.leak_detected ? "LEAK" : "Dry"}
                  </Badge>
                  <Badge variant={mState?.pump_master_on ? "info" : "secondary"} className="tabular-nums">
                    Pump: {mState?.pump_master_on ? `ON · ${Math.round(mState.pump_watts)}W` : "OFF"}
                  </Badge>
                </div>
              </div>
            </CardHeader>
            <CardContent className="space-y-4">
              {/* Compact Live Solenoid Status Strip */}
              <div className="grid grid-cols-2 sm:grid-cols-4 lg:grid-cols-7 gap-2 text-xs">
                {[
                  { label: "Pump Power", on: !!mState?.pump_power_on, ent: room.hardware.pump_power_switch_entity },
                  { label: "Pump Master", on: !!mState?.pump_master_on, ent: room.hardware.pump_entity },
                  { label: "Recirc Valve", on: !!mState?.recirc_valve_on, ent: room.hardware.recirc_valve_entity },
                  { label: "Manifold Intake", on: !!mState?.manifold_intake_on, ent: room.hardware.manifold_intake_entity },
                  { label: "RO Fill Valve", on: !!mState?.fill_valve_on, ent: room.hardware.fill_valve_entity },
                  { label: "Mainline", on: !!mState?.main_line_on, ent: room.hardware.main_line_entity },
                  { label: "Flush / Waste", on: !!(mState?.flush_valve_on || mState?.waste_valve_on), ent: room.hardware.flush_valve_entity || room.hardware.waste_valve_entity },
                ].map((s) => (
                  <div
                    key={s.label}
                    className={cn(
                      "rounded-lg border px-2.5 py-2 flex flex-col gap-0.5",
                      s.on ? "border-sky-500/60 bg-sky-500/10" : "bg-muted/25",
                    )}
                  >
                    <div className="flex items-center justify-between gap-1">
                      <span className="font-medium truncate">{s.label}</span>
                      <span
                        className={cn(
                          "h-2 w-2 rounded-full shrink-0",
                          s.on ? "bg-sky-400" : "bg-muted-foreground/35",
                        )}
                      />
                    </div>
                    <span className="text-[10px] text-muted-foreground truncate font-mono">
                      {s.ent ? s.ent.replace(/^switch\./, "") : "unmapped"}
                    </span>
                  </div>
                ))}
              </div>

              {/* Per-Table Solenoid Status Pills */}
              {zones.length > 0 && (
                <div className="flex flex-wrap items-center gap-1.5 text-xs">
                  <span className="text-[11px] font-medium text-muted-foreground mr-1">
                    Table Solenoids:
                  </span>
                  {zones.map((z) => {
                    const open = mState?.zone_valves_on.includes(z.id) || z.live.valve_open;
                    const flushOpen = mState?.zone_flush_valves_on.includes(z.id);
                    return (
                      <Badge
                        key={z.id}
                        variant={open || flushOpen ? "info" : "outline"}
                        className="font-normal"
                      >
                        Z{z.id} {z.name.split("·")[0].trim()}:{" "}
                        {flushOpen ? "FLUSH" : open ? "OPEN" : "Closed"}
                      </Badge>
                    );
                  })}
                </div>
              )}

              {/* Sequenced Batch & Flush Action Bar */}
              <div className="flex flex-wrap items-center gap-2 pt-1 border-t">
                <select
                  aria-label="Batch Recipe Stage"
                  value={batchStage}
                  onChange={(e) => setBatchStage(e.target.value)}
                  className="h-8 rounded-md border border-input bg-background px-2 text-xs font-medium"
                >
                  <option value="Veg">Recipe: Veg (Bal→Core→Grow→Cln)</option>
                  <option value="Flower">Recipe: Flower (Bal→Core→Bloom→Cln)</option>
                  <option value="Ripen">Recipe: Ripen (Bal→Bloom→Fade→Cln)</option>
                </select>
                <Button
                  size="sm"
                  disabled={seqBusy !== null}
                  onClick={() => triggerSequence("batch_refill", { skip_fill: false })}
                >
                  <Play className="h-3.5 w-3.5" />
                  {seqBusy === "batch_refill" ? "Running..." : "Batch Refill & Dose"}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={seqBusy !== null}
                  onClick={() => triggerSequence("batch_refill", { skip_fill: true })}
                  title="Dose full plain-water tank (guarded if EC >= double-dose limit)"
                >
                  Full-Tank Dose
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={seqBusy !== null}
                  onClick={() => triggerSequence("recirculate", { duration_s: 120 })}
                >
                  <RefreshCw className="h-3.5 w-3.5" /> Recirculate
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={seqBusy !== null}
                  onClick={() => triggerSequence("flush_mainline", { duration_s: mCfg?.flush_duration_s ?? 15 })}
                >
                  Flush Mainline
                </Button>
                {zones.length > 0 && (
                  <div className="flex items-center gap-1">
                    <select
                      aria-label="Select Table to Flush"
                      value={flushZoneId}
                      onChange={(e) => setFlushZoneId(Number(e.target.value))}
                      className="h-8 rounded-md border border-input bg-background px-2 text-xs"
                    >
                      {zones.map((z) => (
                        <option key={z.id} value={z.id}>
                          Z{z.id} · {z.name.split("·")[0].trim()}
                        </option>
                      ))}
                    </select>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={seqBusy !== null}
                      onClick={() =>
                        triggerSequence("flush_table", {
                          zone_id: flushZoneId,
                          duration_s: mCfg?.flush_duration_s ?? 15,
                        })
                      }
                    >
                      Flush Table
                    </Button>
                  </div>
                )}
                <Button
                  size="sm"
                  variant="destructive"
                  className="ml-auto"
                  disabled={seqBusy !== null}
                  onClick={() => triggerSequence("all_off")}
                >
                  <OctagonX className="h-3.5 w-3.5" /> All Off
                </Button>
              </div>

              {/* Latest Executed Sequence Audit */}
              {mState?.sequence_log && mState.sequence_log.length > 0 && (
                <div className="rounded-lg border bg-muted/20 p-3 space-y-1.5">
                  <div className="flex items-center justify-between text-xs">
                    <span className="font-semibold flex items-center gap-1.5">
                      <CheckCircle2 className="h-3.5 w-3.5 text-emerald-500" />
                      Last Sequence: {mState.sequence_log[0].action}
                    </span>
                    <span className="text-[11px] text-muted-foreground tabular-nums">
                      {fmtDateTime(mState.sequence_log[0].at)}
                    </span>
                  </div>
                  <ol className="space-y-0.5 text-[11px] text-muted-foreground list-decimal list-inside">
                    {mState.sequence_log[0].steps.map((step, i) => (
                      <li key={i}>{step}</li>
                    ))}
                  </ol>
                </div>
              )}
            </CardContent>
          </Card>

          {anyPriming && (
            <div className="flex items-center justify-between rounded-lg border border-amber-500/50 bg-amber-500/10 px-4 py-2.5 text-xs">
              <span className="font-medium text-amber-400">
                One or more dosing pump lines are actively priming.
              </span>
              <Button size="sm" variant="destructive" onClick={handleKillAllPrimes}>
                Kill All Primes
              </Button>
            </div>
          )}

          {!overview.demo_mode && (
            <div className="flex justify-end">
              <Button size="sm" variant="outline" onClick={() => setPumpSetup({ pump: null })}>
                <Plus className="h-3.5 w-3.5" /> Add Pump
              </Button>
            </div>
          )}

          <div className="grid gap-4 md:grid-cols-2">
            {dosing_pumps.length === 0 ? (
              <Card className="md:col-span-2">
                <CardContent className="p-8 text-center text-sm text-muted-foreground">
                  No dosing pumps configured for {room.name}.
                </CardContent>
              </Card>
            ) : (
              dosing_pumps.map((pump) => {
                const pct = Math.round(
                  (pump.stock_remaining_l / Math.max(0.1, pump.stock_capacity_l)) *
                    100,
                );
                return (
                  <Card
                    key={pump.id}
                    role="button"
                    tabIndex={0}
                    onClick={() => openInspector({ kind: "pump", pump })}
                    onKeyDown={(e) =>
                      e.key === "Enter" && openInspector({ kind: "pump", pump })
                    }
                    className={`group ${TAPPABLE_CARD_CLS}`}
                  >
                    <CardHeader className="pb-3">
                      <div className="flex items-start justify-between gap-2">
                        <div>
                          <CardTitle className="text-base flex items-center gap-1.5">
                            {pump.name}
                            <TapHint />
                          </CardTitle>
                          <CardDescription>{pump.product}</CardDescription>
                        </div>
                        <Badge variant={pct < 20 ? "warning" : "secondary"}>
                          {pct}% stock
                        </Badge>
                      </div>
                    </CardHeader>
                    <CardContent className="space-y-4">
                      <div className="space-y-1.5">
                        <div className="flex justify-between text-xs text-muted-foreground tabular-nums">
                          <span>Stock remaining</span>
                          <span>
                            {pump.stock_remaining_l.toFixed(1)} /{" "}
                            {pump.stock_capacity_l} L
                          </span>
                        </div>
                        <Progress
                          value={pct}
                          indicatorClassName={
                            pct < 20 ? "bg-amber-500" : "bg-emerald-600"
                          }
                        />
                      </div>
                      <div className="flex items-center justify-between text-xs text-muted-foreground tabular-nums">
                        <span>
                          Recipe: {pump.target_ml_per_100l} mL / 100 L · Cal{" "}
                          {pump.calibrated_ml_per_s} mL/s
                        </span>
                        <span>Last: {fmtDateTime(pump.last_dose_at)}</span>
                      </div>
                      {!overview.demo_mode && <PumpSetupBadge pump={pump} />}
                      <div className="flex flex-wrap items-center gap-2">
                        <Button
                          size="sm"
                          variant="outline"
                          disabled={!overview.demo_mode && pumpGaps(pump).length > 0}
                          onClick={(e) => {
                            e.stopPropagation();
                            setDosePump(pump);
                            setBenchBypass(false);
                            setDoseMl(Math.round(pump.batch_ml || pump.target_ml_per_100l));
                          }}
                        >
                          <Droplet className="h-3.5 w-3.5" /> Sequenced Dose
                        </Button>
                        <Button
                          size="sm"
                          variant={pump.prime_active ? "destructive" : "ghost"}
                          onClick={(e) => {
                            e.stopPropagation();
                            handlePrimeToggle(pump);
                          }}
                        >
                          <Power className="h-3.5 w-3.5" />
                          {pump.prime_active ? "Stop Prime" : "Prime Line"}
                        </Button>
                        {!overview.demo_mode && (
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={(e) => {
                              e.stopPropagation();
                              setPumpSetup({ pump });
                            }}
                          >
                            <Wrench className="h-3.5 w-3.5" /> Set Up
                          </Button>
                        )}
                      </div>
                    </CardContent>
                  </Card>
                );
              })
            )}
          </div>
        </>
      ) : tab === "solenoids" ? (
        <div className="space-y-5">
          {/* Manual Solenoid Control Board with Dead-Head Protection */}
          <Card>
            <CardHeader>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <CardTitle className="text-base flex items-center gap-2">
                    <ShieldCheck className="h-4 w-4 text-emerald-500" />
                    Interlocked Manual Solenoid &amp; Pump Board
                  </CardTitle>
                  <CardDescription>
                    Dead-head protection blocks Pump Power/Master ON unless Recirc, Mainline + a Table valve, Flush, or Waste is open. Closing the last discharge solenoid cuts the pump first.
                  </CardDescription>
                </div>
                <div className="flex items-center gap-2">
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={async () => {
                      const next = !mState?.leak_detected;
                      await api.setSumpLeak(room.id, next);
                      onNotify(
                        next
                          ? "Simulated sump leak: STOP ALL + CS-321 fault latch triggered!"
                          : "Cleared sump leak state",
                      );
                      onRefresh();
                    }}
                  >
                    <AlertTriangle className="h-3.5 w-3.5" />
                    {mState?.leak_detected ? "Reset Sump Leak" : "Test Leak Interlock"}
                  </Button>
                  <Button
                    size="sm"
                    variant="destructive"
                    onClick={() => triggerSequence("all_off")}
                  >
                    <OctagonX className="h-3.5 w-3.5" /> Emergency All OFF
                  </Button>
                </div>
              </div>
            </CardHeader>
            <CardContent className="space-y-4">
              <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
                {[
                  { key: "pump_power", label: "Pump Power Plug", sub: room.hardware.pump_power_switch_entity, on: !!mState?.pump_power_on },
                  { key: "pump_master", label: "Pump Master Relay", sub: room.hardware.pump_entity, on: !!mState?.pump_master_on },
                  { key: "recirc", label: "Recirculation Solenoid", sub: room.hardware.recirc_valve_entity, on: !!mState?.recirc_valve_on },
                  { key: "manifold_intake", label: "Manifold Intake Solenoid", sub: room.hardware.manifold_intake_entity, on: !!mState?.manifold_intake_on },
                  { key: "fill", label: "RO Tank Fill Solenoid", sub: room.hardware.fill_valve_entity, on: !!mState?.fill_valve_on },
                  { key: "main_line", label: "Mainline Isolation Solenoid", sub: room.hardware.main_line_entity, on: !!mState?.main_line_on },
                  { key: "flush", label: "Mainline Flush Solenoid", sub: room.hardware.flush_valve_entity, on: !!mState?.flush_valve_on },
                  { key: "waste", label: "Tank Drain / Waste Solenoid", sub: room.hardware.waste_valve_entity, on: !!mState?.waste_valve_on },
                ].map((item) => (
                  <div
                    key={item.key}
                    className={cn(
                      "flex items-center justify-between gap-2 rounded-lg border p-3",
                      item.on ? "border-sky-500/60 bg-sky-500/10" : "bg-muted/20",
                    )}
                  >
                    <div className="min-w-0">
                      <p className="text-xs font-semibold truncate">{item.label}</p>
                      <p className="text-[10px] text-muted-foreground font-mono truncate">
                        {item.sub || "not mapped"}
                      </p>
                    </div>
                    <Switch
                      checked={item.on}
                      onCheckedChange={(v) => handleSolenoidToggle(item.key, v)}
                      aria-label={item.label}
                    />
                  </div>
                ))}
              </div>

              {zones.length > 0 && (
                <div className="space-y-2 pt-2 border-t">
                  <p className="text-xs font-semibold text-muted-foreground uppercase tracking-wider">
                    Per-Table Irrigation &amp; Flush Solenoids
                  </p>
                  <div className="grid gap-3 sm:grid-cols-2">
                    {zones.map((z) => {
                      const zOpen = mState?.zone_valves_on.includes(z.id) || z.live.valve_open;
                      const fOpen = !!mState?.zone_flush_valves_on.includes(z.id);
                      return (
                        <div key={z.id} className="rounded-lg border p-3 space-y-2">
                          <p className="text-xs font-semibold">
                            Zone {z.id} · {z.name}
                          </p>
                          <div className="flex items-center justify-between text-xs">
                            <span className="text-muted-foreground font-mono truncate pr-2">
                              Feed: {z.valve_entity || "unmapped"}
                            </span>
                            <Switch
                              checked={zOpen}
                              onCheckedChange={(v) => handleSolenoidToggle("zone_valve", v, z.id)}
                              aria-label={`Zone ${z.id} feed solenoid`}
                            />
                          </div>
                          <div className="flex items-center justify-between text-xs">
                            <span className="text-muted-foreground font-mono truncate pr-2">
                              Flush: {z.flush_valve_entity || "optional"}
                            </span>
                            <Switch
                              checked={fOpen}
                              onCheckedChange={(v) => handleSolenoidToggle("zone_flush", v, z.id)}
                              aria-label={`Zone ${z.id} flush solenoid`}
                            />
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </CardContent>
          </Card>

          {/* Entity Mapping, Sequence Timings & Ultrasonic Tank Calibration */}
          {hwDraft && manifoldDraft && (
            <form onSubmit={saveManifoldConfig} className="grid gap-5 lg:grid-cols-2">
              <Card>
                <CardHeader className="pb-3">
                  <CardTitle className="text-base">Home Assistant Solenoid &amp; Sensor Entities</CardTitle>
                  <CardDescription>
                    Map your actual relays, pump power plug/watt meter, sump leak sensor, and per-table solenoids.
                  </CardDescription>
                </CardHeader>
                <CardContent className="space-y-3">
                  <div className="grid gap-3 sm:grid-cols-2">
                    {(
                      [
                        ["pump_power_switch_entity", "Pump Power Switch"],
                        ["pump_power_sensor_entity", "Pump Watt Sensor (W)"],
                        ["pump_entity", "Pump Master Relay"],
                        ["recirc_valve_entity", "Recirculation Solenoid"],
                        ["manifold_intake_entity", "Manifold Intake Solenoid"],
                        ["fill_valve_entity", "RO Fill Solenoid"],
                        ["full_sensor_entity", "Tank Full Sensor"],
                        ["main_line_entity", "Mainline Solenoid"],
                        ["flush_valve_entity", "Mainline Flush Solenoid"],
                        ["waste_valve_entity", "Tank Drain / Waste Solenoid"],
                        ["ultrasonic_tank_entity", "Ultrasonic Depth Sensor (mm)"],
                        ["leak_sensor_entity", "Sump Leak Binary Sensor"],
                      ] as const
                    ).map(([field, label]) => (
                      <div key={field} className="space-y-1">
                        <Label className="text-xs">{label}</Label>
                        <Input
                          className="h-8 text-xs font-mono"
                          value={(hwDraft[field] as string | null | undefined) ?? ""}
                          onChange={(e) =>
                            setHwDraft({
                              ...hwDraft,
                              [field]: e.target.value.trim() || null,
                            })
                          }
                        />
                      </div>
                    ))}
                  </div>

                  {zones.length > 0 && (
                    <div className="space-y-2 pt-2 border-t">
                      <Label className="text-xs font-semibold">Per-Table Solenoid &amp; Flush Entities</Label>
                      {zones.map((z) => (
                        <div key={z.id} className="grid grid-cols-2 gap-2">
                          <Input
                            className="h-8 text-xs font-mono"
                            placeholder={`Z${z.id} valve_entity`}
                            value={zoneValvesDraft[z.id]?.valve ?? ""}
                            onChange={(e) =>
                              setZoneValvesDraft((prev) => ({
                                ...prev,
                                [z.id]: {
                                  valve: e.target.value,
                                  flush: prev[z.id]?.flush ?? "",
                                },
                              }))
                            }
                          />
                          <Input
                            className="h-8 text-xs font-mono"
                            placeholder={`Z${z.id} flush_valve_entity (optional)`}
                            value={zoneValvesDraft[z.id]?.flush ?? ""}
                            onChange={(e) =>
                              setZoneValvesDraft((prev) => ({
                                ...prev,
                                [z.id]: {
                                  valve: prev[z.id]?.valve ?? "",
                                  flush: e.target.value,
                                },
                              }))
                            }
                          />
                        </div>
                      ))}
                    </div>
                  )}
                </CardContent>
              </Card>

              <Card>
                <CardHeader className="pb-3">
                  <CardTitle className="text-base">Sequence Timings, Safety Guards &amp; Ultrasonic Tank</CardTitle>
                  <CardDescription>
                    Pump watt verification, mix delays, auto-pH stock-out guard, and ultrasonic mm→L range.
                  </CardDescription>
                </CardHeader>
                <CardContent className="space-y-4">
                  <div className="grid grid-cols-2 gap-3">
                    <div className="space-y-1">
                      <Label className="text-xs">Min Pump Load (W)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.mix_min_watts}
                        onChange={(e) =>
                          setManifoldDraft({ ...manifoldDraft, mix_min_watts: Number(e.target.value) })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Pre-Mix Recirc (s)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.recirc_premix_s}
                        onChange={(e) =>
                          setManifoldDraft({ ...manifoldDraft, recirc_premix_s: Number(e.target.value) })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Between Concentrates (s)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.stabilize_between_pumps_s}
                        onChange={(e) =>
                          setManifoldDraft({
                            ...manifoldDraft,
                            stabilize_between_pumps_s: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Post-Mix Recirc (s)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.recirc_postmix_s}
                        onChange={(e) =>
                          setManifoldDraft({ ...manifoldDraft, recirc_postmix_s: Number(e.target.value) })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Flush Duration (s)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.flush_duration_s}
                        onChange={(e) =>
                          setManifoldDraft({ ...manifoldDraft, flush_duration_s: Number(e.target.value) })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Manifold Max Run (min)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.manifold_max_run_min}
                        onChange={(e) =>
                          setManifoldDraft({
                            ...manifoldDraft,
                            manifold_max_run_min: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">pH Correct Min EC (mS)</Label>
                      <Input
                        type="number"
                        step="0.1"
                        className="h-8 text-xs"
                        value={manifoldDraft.ec_min_for_ph_correct}
                        onChange={(e) =>
                          setManifoldDraft({
                            ...manifoldDraft,
                            ec_min_for_ph_correct: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Double-Dose Max EC (mS)</Label>
                      <Input
                        type="number"
                        step="0.1"
                        className="h-8 text-xs"
                        value={manifoldDraft.double_dose_max_ec}
                        onChange={(e) =>
                          setManifoldDraft({
                            ...manifoldDraft,
                            double_dose_max_ec: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Ultrasonic Full (mm)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.ultrasonic_full_mm}
                        onChange={(e) =>
                          setManifoldDraft({
                            ...manifoldDraft,
                            ultrasonic_full_mm: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">Ultrasonic Empty (mm)</Label>
                      <Input
                        type="number"
                        className="h-8 text-xs"
                        value={manifoldDraft.ultrasonic_empty_mm}
                        onChange={(e) =>
                          setManifoldDraft({
                            ...manifoldDraft,
                            ultrasonic_empty_mm: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                  </div>
                  <div className="flex items-center justify-between rounded-lg border px-3 py-2 text-xs">
                    <span>Auto pH Correction after Batch Mix</span>
                    <Switch
                      checked={manifoldDraft.auto_ph_correct_enabled}
                      onCheckedChange={(v) =>
                        setManifoldDraft({ ...manifoldDraft, auto_ph_correct_enabled: v })
                      }
                    />
                  </div>
                  {room.control_mode === "live" && (
                    <p className="text-xs text-muted-foreground">{LIVE_MAPPING_NOTE}</p>
                  )}
                  <Button type="submit" size="sm" disabled={savingManifold}>
                    <Save className="h-3.5 w-3.5" />
                    {savingManifold ? "Saving..." : "Save Solenoids & Sequence Config"}
                  </Button>
                </CardContent>
              </Card>
            </form>
          )}
        </div>
      ) : (
        <div className="grid gap-5 lg:grid-cols-2">
          {/* 2-Point Feed pH / EC Calibration */}
          <Card>
            <CardHeader>
              <CardTitle className="text-base flex items-center gap-2">
                <Wrench className="h-4 w-4" /> Two-Point Feed Probe Calibration
              </CardTitle>
              <CardDescription>
                Computes linear slope & offset and validates probe electrode efficiency (75–125%).
              </CardDescription>
            </CardHeader>
            <CardContent>
              <form onSubmit={submitFeedCal} className="space-y-4">
                <div className="flex gap-2">
                  <Button
                    type="button"
                    size="sm"
                    variant={calProbe === "ph" ? "default" : "outline"}
                    onClick={() => {
                      setCalProbe("ph");
                      setLowRef(4.01);
                      setLowMeas(4.08);
                      setHighRef(7.0);
                      setHighMeas(7.05);
                    }}
                  >
                    pH Probe (4.01 / 7.00)
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant={calProbe === "ec" ? "default" : "outline"}
                    onClick={() => {
                      setCalProbe("ec");
                      setLowRef(1.41);
                      setLowMeas(1.38);
                      setHighRef(2.77);
                      setHighMeas(2.72);
                    }}
                  >
                    EC Probe (1.41 / 2.77 mS)
                  </Button>
                </div>

                <div className="grid grid-cols-2 gap-3">
                  <div className="space-y-1">
                    <Label>Low Buffer Reference</Label>
                    <Input
                      type="number"
                      step="0.01"
                      value={lowRef}
                      onChange={(e) => setLowRef(Number(e.target.value))}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>Low Probe Reading</Label>
                    <Input
                      type="number"
                      step="0.01"
                      value={lowMeas}
                      onChange={(e) => setLowMeas(Number(e.target.value))}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>High Buffer Reference</Label>
                    <Input
                      type="number"
                      step="0.01"
                      value={highRef}
                      onChange={(e) => setHighRef(Number(e.target.value))}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>High Probe Reading</Label>
                    <Input
                      type="number"
                      step="0.01"
                      value={highMeas}
                      onChange={(e) => setHighMeas(Number(e.target.value))}
                    />
                  </div>
                </div>

                <Button type="submit" size="sm">
                  Compute & Save Calibration
                </Button>

                {calResult && (
                  <div className="rounded-lg border p-3 text-xs space-y-1">
                    <div className="flex items-center justify-between">
                      <span className="font-medium">Calibration Result</span>
                      <Badge variant={calResult.valid ? "success" : "destructive"}>
                        {calResult.valid ? "Valid" : "Rejected"}
                      </Badge>
                    </div>
                    <p className="text-muted-foreground">{calResult.note}</p>
                  </div>
                )}
              </form>
            </CardContent>
          </Card>

          {/* Dosing Pump Flow Catch-Test Calibration */}
          <Card>
            <CardHeader>
              <CardTitle className="text-base">
                Dosing Pump Flow Calibration
              </CardTitle>
              <CardDescription>
                Run a timed catch test into a graduated cylinder to calibrate mL/s delivery.
              </CardDescription>
            </CardHeader>
            <CardContent>
              {dosing_pumps.length === 0 ? (
                <p className="text-sm text-muted-foreground">
                  No dosing pumps in this room.
                </p>
              ) : (
                <form onSubmit={submitPumpCal} className="space-y-4">
                  <div className="space-y-1">
                    <Label>Dosing Pump</Label>
                    <select
                      value={calPumpId}
                      onChange={(e) => setCalPumpId(e.target.value)}
                      className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm"
                    >
                      {dosing_pumps.map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.name} (current {p.calibrated_ml_per_s} mL/s)
                        </option>
                      ))}
                    </select>
                  </div>
                  <div className="grid grid-cols-2 gap-3">
                    <div className="space-y-1">
                      <Label>Measured Catch (mL)</Label>
                      <Input
                        type="number"
                        step="1"
                        min={1}
                        value={catchMl}
                        onChange={(e) => setCatchMl(Number(e.target.value))}
                      />
                    </div>
                    <div className="space-y-1">
                      <Label>Test Duration (seconds)</Label>
                      <Input
                        type="number"
                        step="1"
                        min={2}
                        value={catchSec}
                        onChange={(e) => setCatchSec(Number(e.target.value))}
                      />
                    </div>
                  </div>
                  <p className="text-xs text-muted-foreground tabular-nums">
                    Computed rate:{" "}
                    <strong>
                      {(catchMl / Math.max(1, catchSec)).toFixed(3)} mL/s
                    </strong>
                  </p>
                  <Button type="submit" size="sm">
                    Save Pump Calibration
                  </Button>
                </form>
              )}
            </CardContent>
          </Card>
        </div>
      )}

      {pumpSetup && (
        <DosingPumpDialog
          open
          roomId={room.id}
          pump={pumpSetup.pump}
          onOpenChange={(o) => !o && setPumpSetup(null)}
          onNotify={onNotify}
          onRefresh={onRefresh}
        />
      )}

      {/* In-Situ Metric Inspectors (Tank, Feed EC, Feed pH, Stock Pump) */}
      <MetricInspector
        open={inspector?.kind === "tank"}
        onOpenChange={(o) => !o && setInspector(null)}
        title={`Feed Reservoir · ${room.name}`}
        subtitle={`Capacity ${room.env.tank_capacity_l} L · Room draw ~${dailyRoomL.toFixed(1)} L/day`}
        liveValue={`${room.env.tank_level_pct?.toFixed(0) ?? "—"}%`}
        badge={{
          label: daysUntilCutoff === null ? "No reading" : `~${daysUntilCutoff} days to cutoff`,
          variant: daysUntilCutoff === null || daysUntilCutoff < 1.5 ? "warning" : "success",
        }}
        tooltip="Irrigation automatically pauses with CS-901 whenever reservoir level drops below the minimum cutoff to prevent running the main pump dry."
        footer={
          <Button
            size="sm"
            disabled={savingBand}
            onClick={() =>
              saveRoomSafetyPatch(
                { tank_min_pct: editTankMin },
                `Updated CS-901 tank cutoff to ${editTankMin}%`,
              )
            }
          >
            <Save className="h-3.5 w-3.5" /> Save Cutoff
          </Button>
        }
      >
        <RangeBandGraphic
          value={room.env.tank_level_pct}
          domainMin={0}
          domainMax={100}
          bandMin={editTankMin}
          bandMax={100}
          unit="%"
          lowLabel={`CS-901 Cutoff ${editTankMin}%`}
          highLabel="Full 100%"
        />
        <InspectorTrendChart
          key="tank-level"
          source={{ roomId: room.id, sensor: "tank_level_entity" }}
          title="Reservoir Level History (%)"
          seriesSpec={{
            current: room.env.tank_level_pct,
            amplitude: 4,
            seedOffset: 1.2,
            minClamp: 0,
            maxClamp: 100,
            decimals: 1,
            mode: "drawdown",
            drawdownRatePerDay: (dailyRoomL / Math.max(1, room.env.tank_capacity_l)) * 100,
          }}
          unit="%"
          color="#38bdf8"
          bandMin={editTankMin}
          bandMax={100}
          domain={[0, 100]}
        />
        <div className="grid grid-cols-2 gap-3 text-xs tabular-nums">
          <div className="rounded-lg border p-2.5">
            <span className="text-muted-foreground block">Usable Volume</span>
            <strong className="text-sm">{usableTankL?.toFixed(0) ?? "—"} L</strong>
          </div>
          <div className="rounded-lg border p-2.5">
            <span className="text-muted-foreground block">HA Sensor</span>
            <strong className="font-mono text-[11px]">
              {room.hardware.tank_level_entity ?? "unmapped"}
            </strong>
          </div>
        </div>
        <div className="space-y-1.5 pt-1 border-t">
          <Label className="text-xs">Minimum Safety Cutoff (% · CS-901)</Label>
          <Input
            type="number"
            min={5}
            max={50}
            step={1}
            value={editTankMin}
            onChange={(e) => setEditTankMin(Number(e.target.value))}
          />
        </div>
      </MetricInspector>

      <MetricInspector
        open={inspector?.kind === "ec"}
        onOpenChange={(o) => !o && setInspector(null)}
        title={`Feed Tank EC · ${room.name}`}
        subtitle={
          room.env.feed_ec === null
            ? "No feed EC reading"
            : `Est. TDS ${Math.round(room.env.feed_ec * 500)} ppm (500) · ${Math.round(room.env.feed_ec * 700)} ppm (700)`
        }
        liveValue={`${room.env.feed_ec?.toFixed(2) ?? "—"} mS`}
        badge={feedEcBadge}
        tooltip="The source-water guard (CS-808) blocks irrigation fail-closed if Feed EC drifts outside this allowed safety window."
        footer={
          <>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                setInspector(null);
                setCalProbe("ec");
                setLowRef(1.41);
                setLowMeas(1.38);
                setHighRef(2.77);
                setHighMeas(2.72);
                setTab("cal");
              }}
            >
              <Wrench className="h-3.5 w-3.5" /> 2-Point EC Cal
            </Button>
            <Button
              size="sm"
              disabled={savingBand}
              onClick={() =>
                saveRoomSafetyPatch(
                  { feed_ec_min: editEcMin, feed_ec_max: editEcMax },
                  `Updated Feed EC safety band to ${editEcMin.toFixed(1)}–${editEcMax.toFixed(1)} mS/cm`,
                )
              }
            >
              <Save className="h-3.5 w-3.5" /> Save EC Band
            </Button>
          </>
        }
      >
        <RangeBandGraphic
          value={room.env.feed_ec}
          domainMin={0}
          domainMax={5}
          bandMin={editEcMin}
          bandMax={editEcMax}
          unit=" mS"
        />
        <InspectorTrendChart
          key="feed-ec"
          source={{ roomId: room.id, sensor: "feed_ec_entity" }}
          title="Feed EC History (mS/cm)"
          seriesSpec={{
            current: room.env.feed_ec,
            amplitude: 0.14,
            seedOffset: 2.1,
            minClamp: 0.5,
            maxClamp: 5.0,
            decimals: 2,
            mode: "steady",
          }}
          unit=" mS"
          color="#0ea5e9"
          bandMin={editEcMin}
          bandMax={editEcMax}
          domain={[Math.max(0, editEcMin - 0.6), editEcMax + 0.6]}
        />
        <div className="grid grid-cols-2 gap-3 pt-1 border-t">
          <div className="space-y-1">
            <Label className="text-xs">Allowed Min EC (mS/cm)</Label>
            <Input
              type="number"
              step={0.1}
              value={editEcMin}
              onChange={(e) => setEditEcMin(Number(e.target.value))}
            />
          </div>
          <div className="space-y-1">
            <Label className="text-xs">Allowed Max EC (mS/cm)</Label>
            <Input
              type="number"
              step={0.1}
              value={editEcMax}
              onChange={(e) => setEditEcMax(Number(e.target.value))}
            />
          </div>
        </div>
      </MetricInspector>

      <MetricInspector
        open={inspector?.kind === "ph"}
        onOpenChange={(o) => !o && setInspector(null)}
        title={`Feed Tank pH · ${room.name}`}
        subtitle={`Sensor: ${room.hardware.feed_ph_entity ?? "unmapped"}`}
        liveValue={`${room.env.feed_ph?.toFixed(2) ?? "—"} pH`}
        badge={feedPhBadge}
        tooltip="Athena mineral schedules target 5.8–6.0 pH in Rockwool and Coco for optimal Ca/Mg and micronutrient uptake. Out-of-band pH holds shots automatically."
        footer={
          <>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                setInspector(null);
                setCalProbe("ph");
                setLowRef(4.01);
                setLowMeas(4.08);
                setHighRef(7.0);
                setHighMeas(7.05);
                setTab("cal");
              }}
            >
              <Wrench className="h-3.5 w-3.5" /> 2-Point pH Cal
            </Button>
            <Button
              size="sm"
              disabled={savingBand}
              onClick={() =>
                saveRoomSafetyPatch(
                  { feed_ph_min: editPhMin, feed_ph_max: editPhMax },
                  `Updated Feed pH safety band to ${editPhMin.toFixed(1)}–${editPhMax.toFixed(1)} pH`,
                )
              }
            >
              <Save className="h-3.5 w-3.5" /> Save pH Band
            </Button>
          </>
        }
      >
        <RangeBandGraphic
          value={room.env.feed_ph}
          domainMin={4.5}
          domainMax={7.5}
          bandMin={editPhMin}
          bandMax={editPhMax}
          target={5.8}
          unit=" pH"
        />
        <InspectorTrendChart
          key="feed-ph"
          source={{ roomId: room.id, sensor: "feed_ph_entity" }}
          title="Feed pH History"
          seriesSpec={{
            current: room.env.feed_ph,
            amplitude: 0.12,
            seedOffset: 4.3,
            minClamp: 4.5,
            maxClamp: 7.5,
            decimals: 2,
            mode: "steady",
          }}
          unit=" pH"
          color="#10b981"
          bandMin={editPhMin}
          bandMax={editPhMax}
          target={5.8}
          domain={[Math.max(4.5, editPhMin - 0.5), Math.min(7.5, editPhMax + 0.5)]}
        />
        <div className="grid grid-cols-2 gap-3 pt-1 border-t">
          <div className="space-y-1">
            <Label className="text-xs">Allowed Min pH</Label>
            <Input
              type="number"
              step={0.1}
              value={editPhMin}
              onChange={(e) => setEditPhMin(Number(e.target.value))}
            />
          </div>
          <div className="space-y-1">
            <Label className="text-xs">Allowed Max pH</Label>
            <Input
              type="number"
              step={0.1}
              value={editPhMax}
              onChange={(e) => setEditPhMax(Number(e.target.value))}
            />
          </div>
        </div>
      </MetricInspector>

      <MetricInspector
        open={inspector?.kind === "pump"}
        onOpenChange={(o) => !o && setInspector(null)}
        title={inspector?.kind === "pump" ? inspector.pump.name : "Stock Pump"}
        subtitle={inspector?.kind === "pump" ? inspector.pump.product : ""}
        liveValue={
          inspector?.kind === "pump"
            ? `${inspector.pump.stock_remaining_l.toFixed(1)} L`
            : undefined
        }
        badge={
          inspector?.kind === "pump"
            ? {
                label: `${Math.round(
                  (inspector.pump.stock_remaining_l /
                    Math.max(0.1, inspector.pump.stock_capacity_l)) *
                    100,
                )}% remaining`,
                variant: "info",
              }
            : undefined
        }
        tooltip="Projected stock depletion assumes full reservoir refills using this pump's configured mL/100L recipe rate."
        footer={
          inspector?.kind === "pump" ? (
            <>
              <Button
                size="sm"
                variant="outline"
                onClick={() => {
                  const p = inspector.pump;
                  setInspector(null);
                  setCalPumpId(p.id);
                  setTab("cal");
                }}
              >
                <Wrench className="h-3.5 w-3.5" /> Calibrate Flow
              </Button>
              <Button
                size="sm"
                onClick={() => {
                  const p = inspector.pump;
                  setInspector(null);
                  setDosePump(p);
                  setDoseMl(
                    Math.round(
                      (p.target_ml_per_100l * (room.env.tank_litres ?? 0)) / 100,
                    ),
                  );
                }}
              >
                <Droplet className="h-3.5 w-3.5" /> Dose Now
              </Button>
            </>
          ) : null
        }
      >
        {inspector?.kind === "pump" && (() => {
          const p = inspector.pump;
          const mlPerFullTank =
            (p.target_ml_per_100l * room.env.tank_capacity_l) / 100;
          const batchesLeft = Math.floor(
            (p.stock_remaining_l * 1000) / Math.max(1, mlPerFullTank),
          );
          const dailyStockL =
            ((p.target_ml_per_100l / 100) * dailyRoomL) / 1000;
          return (
            <>
              <div className="grid grid-cols-3 gap-2.5 text-xs tabular-nums">
                <div className="rounded-lg border p-2.5">
                  <span className="text-muted-foreground block">Mixes Left</span>
                  <strong className="text-sm">{batchesLeft} tanks</strong>
                </div>
                <div className="rounded-lg border p-2.5">
                  <span className="text-muted-foreground block">Recipe Rate</span>
                  <strong className="text-sm">{p.target_ml_per_100l} mL/100L</strong>
                </div>
                <div className="rounded-lg border p-2.5">
                  <span className="text-muted-foreground block">Pump Flow</span>
                  <strong className="text-sm">{p.calibrated_ml_per_s} mL/s</strong>
                </div>
              </div>
              <InspectorTrendChart
                key={p.id}
                title="Stock Tank Level History (L)"
                defaultPreset="1w"
                seriesSpec={{
                  current: p.stock_remaining_l,
                  amplitude: 0.4,
                  seedOffset: p.stock_remaining_l + 3,
                  minClamp: 0,
                  maxClamp: p.stock_capacity_l,
                  decimals: 2,
                  mode: "drawdown",
                  drawdownRatePerDay: Math.max(0.15, dailyStockL),
                }}
                unit=" L"
                color="#10b981"
                bandMin={p.stock_capacity_l * 0.2}
                bandMax={p.stock_capacity_l}
                domain={[0, p.stock_capacity_l]}
              />
              <p className="text-xs text-muted-foreground tabular-nums">
                Full {room.env.tank_capacity_l} L tank batch uses{" "}
                <strong>{Math.round(mlPerFullTank)} mL</strong> (~
                {(mlPerFullTank / Math.max(0.1, p.calibrated_ml_per_s)).toFixed(0)}s runtime).
              </p>
            </>
          );
        })()}
      </MetricInspector>

      {/* Confirmed Sequenced Dose Dialog */}
      <Dialog
        open={dosePump !== null}
        onOpenChange={(o) => {
          if (!o) {
            setDosePump(null);
            setBenchBypass(false);
          }
        }}
        title={dosePump ? `Confirm Sequenced Dose · ${dosePump.name}` : "Confirm Dose"}
        description="Never doses into a stagnant manifold: isolates irrigation, opens recirculation, verifies pump wattage, doses, mixes, then shuts down in reverse."
        footer={
          <>
            <Button variant="outline" onClick={() => setDosePump(null)}>
              Cancel
            </Button>
            <Button onClick={confirmDose} disabled={running}>
              {running
                ? "Running Sequence..."
                : benchBypass
                  ? `Bench Dose ${doseMl} mL`
                  : `Run Sequenced Dose (${doseMl} mL)`}
            </Button>
          </>
        }
      >
        {dosePump && (
          <div className="space-y-3.5">
            <div className="space-y-1.5">
              <Label>Volume to dose (mL)</Label>
              <Input
                type="number"
                min={1}
                max={5000}
                value={doseMl}
                onChange={(e) => setDoseMl(Number(e.target.value))}
              />
            </div>

            {!benchBypass ? (
              <div className="rounded-lg border border-emerald-500/35 bg-emerald-500/10 p-3 text-xs space-y-1">
                <p className="font-semibold text-emerald-400">
                  Mandatory Hydraulic Safety Sequence:
                </p>
                <ol className="list-decimal list-inside space-y-0.5 text-muted-foreground">
                  <li>Close Mainline, Flush, Waste &amp; all Table Solenoids</li>
                  <li>Open Recirculation + Manifold Intake Solenoids (readback ON)</li>
                  <li>
                    Energize Pump Power + Master &amp; verify &gt;= {mCfg?.mix_min_watts ?? 100} W
                  </li>
                  <li>Pre-mix ({mCfg?.recirc_premix_s ?? 120}s) → Dose {doseMl} mL ({dosePump.product})</li>
                  <li>Post-mix ({mCfg?.recirc_postmix_s ?? 300}s) → Pump OFF → Recirc Solenoids OFF</li>
                </ol>
              </div>
            ) : (
              <div className="rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-300">
                Bench Calibration Bypass enabled — confirm dosing tube is disconnected into a graduated cylinder outside the tank.
              </div>
            )}

            <label className="flex items-center gap-2 text-xs text-muted-foreground cursor-pointer select-none">
              <input
                type="checkbox"
                checked={benchBypass}
                onChange={(e) => setBenchBypass(e.target.checked)}
                className="rounded border-input"
              />
              Bench calibration catch-test (skip pump &amp; recirculation)
            </label>

            <p className="text-xs text-muted-foreground tabular-nums">
              Product: <strong>{dosePump.product}</strong> · Est. pump run:{" "}
              {(doseMl / Math.max(0.1, dosePump.calibrated_ml_per_s)).toFixed(1)}s (600s CS-801 cap)
            </p>
          </div>
        )}
      </Dialog>
    </div>
  );
}
