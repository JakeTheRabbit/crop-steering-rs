import * as React from "react";
import {
  Droplets,
  Fan,
  Gauge,
  Pause,
  Play,
  ShieldAlert,
  Smartphone,
  Sun,
  Wind,
  Wrench,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Dialog } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { api } from "@/lib/api";
import type { CatchTestResult, OverviewResponse, Zone } from "@/lib/types";

interface FloorModePageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  initialZoneId?: number | null;
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

/**
 * Room Remote — dead-simple, zero-form-bloat 1-tap controls for when you're
 * physically standing in the grow room with your phone.
 */
export function FloorModePage({
  overview,
  selectedRoomId,
  initialZoneId,
  onRefresh,
  onNotify,
}: FloorModePageProps) {
  const bundle =
    overview.rooms.find((b) => b.room.id === selectedRoomId) ??
    overview.rooms[0];

  const [shotZone, setShotZone] = React.useState<Zone | null>(null);
  const [shotSec, setShotSec] = React.useState(30);
  const [firing, setFiring] = React.useState(false);
  const [busyKey, setBusyKey] = React.useState<string | null>(null);

  // Optional 1-tap tools (kept out of the way until tapped)
  const [catchOpen, setCatchOpen] = React.useState(false);
  const [catchZoneId, setCatchZoneId] = React.useState<number>(
    initialZoneId ?? bundle?.zones[0]?.id ?? 1,
  );
  const [catchSec, setCatchSec] = React.useState(30);
  const [caughtMl, setCaughtMl] = React.useState("10");
  const [catchResult, setCatchResult] = React.useState<CatchTestResult | null>(null);

  const [runoffOpen, setRunoffOpen] = React.useState(false);
  const [runoffZoneId, setRunoffZoneId] = React.useState<number>(
    initialZoneId ?? bundle?.zones[0]?.id ?? 1,
  );
  const [runoffEc, setRunoffEc] = React.useState("");
  const [runoffPh, setRunoffPh] = React.useState("");

  React.useEffect(() => {
    if (!bundle) return;
    if (bundle.zones[0] && !bundle.zones.some((z) => z.id === catchZoneId)) {
      setCatchZoneId(bundle.zones[0].id);
      setRunoffZoneId(bundle.zones[0].id);
    }
  }, [bundle?.room.id]);

  if (!bundle) return null;
  const { room, zones } = bundle;
  const env = room.env;
  /** null: not mapped, so there is nothing to read or to switch. */
  const dimmerPct = room.hardware.light_dimmer_entity ? (env.light_dimmer_pct ?? null) : null;
  const exhaustPct = room.hardware.exhaust_fan_entity ? (env.exhaust_fan_pct ?? null) : null;
  const workModeActive = !env.co2_injecting && dimmerPct !== null && dimmerPct <= 50;

  async function runClimateAction(
    key: string,
    body: Parameters<typeof api.sendClimateCommand>[1],
    msg: string,
  ) {
    setBusyKey(key);
    try {
      await api.sendClimateCommand(room.id, body);
      onNotify(msg);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Command failed");
    } finally {
      setBusyKey(null);
    }
  }

  async function toggleWorkMode() {
    if (workModeActive) {
      await runClimateAction(
        "work",
        { light_dimmer_pct: 90, co2_injecting: true },
        "Work Mode OFF — lights & CO₂ back to normal",
      );
    } else {
      await runClimateAction(
        "work",
        { co2_injecting: false, light_dimmer_pct: 40 },
        "Work Mode ON — CO₂ paused & lights dimmed to 40%",
      );
    }
  }

  async function toggleZonePause(z: Zone) {
    setBusyKey(`zone-${z.id}`);
    try {
      await api.patchZoneControls(room.id, z.id, { enabled: !z.enabled });
      onNotify(`${z.name} ${z.enabled ? "paused" : "resumed"}`);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to update zone");
    } finally {
      setBusyKey(null);
    }
  }

  async function confirmShot() {
    if (!shotZone) return;
    setFiring(true);
    try {
      await api.runTestShot(room.id, shotZone.id, shotSec);
      onNotify(`Ran ${shotSec}s shot on ${shotZone.name}`);
      setShotZone(null);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Shot failed");
    } finally {
      setFiring(false);
    }
  }

  async function handleCatch(apply: boolean) {
    const ml = Number(caughtMl);
    if (!Number.isFinite(ml) || ml <= 0) {
      onNotify("Enter mL caught");
      return;
    }
    try {
      const res = await api.runCatchTest(room.id, catchZoneId, {
        measured_ml: ml,
        duration_s: catchSec,
        apply_to_zone: apply,
      });
      setCatchResult(res.result);
      if (apply) {
        onNotify(`Updated dripper flow to ${res.result.actual_lph} L/h`);
        setCatchOpen(false);
        onRefresh();
      }
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Catch test failed");
    }
  }

  async function saveQuickRunoff(e: React.FormEvent) {
    e.preventDefault();
    try {
      const res = await api.recordSpotCheck(room.id, runoffZoneId, {
        runoff_ec: runoffEc ? Number(runoffEc) : null,
        runoff_ph: runoffPh ? Number(runoffPh) : null,
        runoff_pct: null,
        note: "",
      });
      const drift = res.spot_check.drift_ec;
      onNotify(
        drift !== null && Math.abs(drift) >= 0.7
          ? `Saved — probe drift ${drift >= 0 ? "+" : ""}${drift} mS flagged`
          : "Runoff check saved",
      );
      setRunoffEc("");
      setRunoffPh("");
      setRunoffOpen(false);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Save failed");
    }
  }

  return (
    <div className="space-y-5 max-w-2xl mx-auto">
      {/* Minimal Header */}
      <div className="flex items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <Smartphone className="h-5 w-5 text-primary" />
            Room Remote · {room.name}
          </h1>
          <p className="text-sm text-muted-foreground">
            Quick thumb buttons for when you're standing in the room.
          </p>
        </div>
      </div>

      {/* 1-Tap Room Toggles (Work Mode, Lights, CO2, Fans) */}
      <div className="grid grid-cols-2 gap-2.5">
        <button
          type="button"
          disabled={busyKey === "work"}
          onClick={toggleWorkMode}
          className={`col-span-2 flex items-center justify-between rounded-xl border p-4 text-left transition-colors cursor-pointer ${
            workModeActive
              ? "border-amber-500/60 bg-amber-500/10"
              : "bg-card hover:bg-accent/40"
          }`}
        >
          <div className="flex items-center gap-3">
            <ShieldAlert
              className={`h-5 w-5 ${workModeActive ? "text-amber-500" : "text-muted-foreground"}`}
            />
            <div>
              <p className="text-sm font-semibold">
                {workModeActive ? "Work Mode Active" : "Working in Room"}
              </p>
              <p className="text-xs text-muted-foreground">
                {workModeActive
                  ? "CO₂ paused & lights dimmed — tap to resume normal"
                  : "1 tap pauses CO₂ & dims lights to 40%"}
              </p>
            </div>
          </div>
          <Badge variant={workModeActive ? "warning" : "secondary"}>
            {workModeActive ? "ON" : "OFF"}
          </Badge>
        </button>

        <button
          type="button"
          disabled={busyKey === "co2" || !room.hardware.co2_valve_entity}
          onClick={() =>
            runClimateAction(
              "co2",
              { co2_injecting: !env.co2_injecting },
              `CO₂ solenoid ${!env.co2_injecting ? "ON" : "OFF"}`,
            )
          }
          className="flex items-center justify-between rounded-xl border bg-card p-3.5 hover:bg-accent/40 transition-colors cursor-pointer"
        >
          <div className="flex items-center gap-2.5 text-left">
            <Wind className="h-4 w-4 text-indigo-400 shrink-0" />
            <div>
              <p className="text-xs font-medium">CO₂</p>
              <p className="text-sm font-semibold tabular-nums">
                {env.co2_ppm != null ? `${Math.round(env.co2_ppm)} ppm` : "—"}
              </p>
            </div>
          </div>
          <Badge variant={env.co2_injecting ? "success" : "secondary"}>
            {!room.hardware.co2_valve_entity ? "Not mapped" : env.co2_injecting ? "ON" : "OFF"}
          </Badge>
        </button>

        <button
          type="button"
          disabled={busyKey === "dim" || dimmerPct === null}
          onClick={() => {
            const next = (dimmerPct ?? 0) > 50 ? 40 : 90;
            runClimateAction("dim", { light_dimmer_pct: next }, `Lights set to ${next}%`);
          }}
          className="flex items-center justify-between rounded-xl border bg-card p-3.5 hover:bg-accent/40 transition-colors cursor-pointer"
        >
          <div className="flex items-center gap-2.5 text-left">
            <Sun className="h-4 w-4 text-amber-400 shrink-0" />
            <div>
              <p className="text-xs font-medium">Lights</p>
              <p className="text-sm font-semibold tabular-nums">
                {dimmerPct === null ? "—" : `${dimmerPct}%`}
              </p>
            </div>
          </div>
          <Badge variant="outline">
            {dimmerPct === null ? "Not mapped" : dimmerPct > 50 ? "Dim" : "Full"}
          </Badge>
        </button>

        <button
          type="button"
          disabled={busyKey === "exhaust" || exhaustPct === null}
          onClick={() => {
            const next = (exhaustPct ?? 0) > 20 ? 0 : 100;
            runClimateAction(
              "exhaust",
              { exhaust_fan_pct: next },
              next > 0 ? "Exhaust purge ON (100%)" : "Exhaust purge OFF",
            );
          }}
          className="flex items-center justify-between rounded-xl border bg-card p-3.5 hover:bg-accent/40 transition-colors cursor-pointer"
        >
          <div className="flex items-center gap-2.5 text-left">
            <Fan className="h-4 w-4 text-sky-400 shrink-0" />
            <div>
              <p className="text-xs font-medium">Air Purge</p>
              <p className="text-sm font-semibold tabular-nums">
                {exhaustPct === null ? "—" : `${exhaustPct}%`}
              </p>
            </div>
          </div>
          <Badge variant={(exhaustPct ?? 0) > 20 ? "info" : "secondary"}>
            {exhaustPct === null ? "Not mapped" : exhaustPct > 20 ? "PURGE" : "IDLE"}
          </Badge>
        </button>

        <button
          type="button"
          disabled={busyKey === "dehu" || !room.hardware.dehumidifier_1_entity}
          onClick={() =>
            runClimateAction(
              "dehu",
              { dehu_1_on: !env.dehu_1_on },
              `Dehumidifier 1 ${!env.dehu_1_on ? "ON" : "OFF"}`,
            )
          }
          className="flex items-center justify-between rounded-xl border bg-card p-3.5 hover:bg-accent/40 transition-colors cursor-pointer"
        >
          <div className="flex items-center gap-2.5 text-left">
            <Droplets className="h-4 w-4 text-cyan-400 shrink-0" />
            <div>
              <p className="text-xs font-medium">Dehu 1</p>
              <p className="text-sm font-semibold tabular-nums">
                {env.humidity_pct != null ? `${env.humidity_pct.toFixed(0)}% RH` : "—"}
              </p>
            </div>
          </div>
          <Badge variant={env.dehu_1_on ? "info" : "secondary"}>
            {!room.hardware.dehumidifier_1_entity ? "Not mapped" : env.dehu_1_on ? "ON" : "OFF"}
          </Badge>
        </button>
      </div>

      {/* Bench / Zone Quick Actions */}
      <div className="space-y-2.5">
        <p className="text-xs font-medium text-muted-foreground uppercase tracking-wider px-0.5">
          Benches & Valves
        </p>
        {zones.map((z) => (
          <Card key={z.id}>
            <CardContent className="p-3.5 flex items-center justify-between gap-3">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <p className="text-sm font-semibold truncate">{z.name}</p>
                  <Badge variant={z.enabled ? "outline" : "warning"} className="text-[10px]">
                    {z.enabled ? z.live.phase : "PAUSED"}
                  </Badge>
                </div>
                <p className="text-xs text-muted-foreground tabular-nums mt-0.5">
                  VWC {z.live.vwc?.toFixed(1) ?? "—"}% · EC {z.live.ec?.toFixed(2) ?? "—"} mS ·{" "}
                  {z.live.daily_vol_l.toFixed(1)} L today
                </p>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busyKey === `zone-${z.id}`}
                  onClick={() => toggleZonePause(z)}
                  className="h-9"
                >
                  {z.enabled ? (
                    <>
                      <Pause className="h-3.5 w-3.5" /> Pause
                    </>
                  ) : (
                    <>
                      <Play className="h-3.5 w-3.5" /> Resume
                    </>
                  )}
                </Button>
                <Button
                  size="sm"
                  onClick={() => {
                    setShotZone(z);
                    setShotSec(30);
                  }}
                  className="h-9"
                >
                  <Droplets className="h-3.5 w-3.5" /> Shot
                </Button>
              </div>
            </CardContent>
          </Card>
        ))}
      </div>

      {/* Optional Calibration Tools — tucked out of the way */}
      <div className="flex flex-wrap gap-2 pt-2 border-t">
        <Button
          size="sm"
          variant="outline"
          onClick={() => {
            setCatchResult(null);
            setCatchOpen(true);
          }}
        >
          <Gauge className="h-3.5 w-3.5" /> Dripper Flow Check
        </Button>
        <Button size="sm" variant="outline" onClick={() => setRunoffOpen(true)}>
          <Wrench className="h-3.5 w-3.5" /> Check Probe Drift (EC/pH)
        </Button>
      </div>

      {/* Manual Shot Confirmation */}
      <Dialog
        open={!!shotZone}
        onOpenChange={(o) => !o && setShotZone(null)}
        title={`Manual Shot · ${shotZone?.name ?? ""}`}
        description="Opens the zone valve for the selected duration with full safety checks."
        footer={
          <>
            <Button variant="outline" onClick={() => setShotZone(null)}>
              Cancel
            </Button>
            <Button onClick={confirmShot} disabled={firing}>
              <Play className="h-4 w-4" />
              {firing ? "Running..." : `Run ${shotSec}s Shot`}
            </Button>
          </>
        }
      >
        <div className="flex gap-2">
          {[15, 30, 60, 120].map((s) => (
            <Button
              key={s}
              size="sm"
              variant={shotSec === s ? "default" : "outline"}
              onClick={() => setShotSec(s)}
              className="flex-1 tabular-nums"
            >
              {s}s
            </Button>
          ))}
        </div>
      </Dialog>

      {/* Optional Dripper Flow Check */}
      <Dialog
        open={catchOpen}
        onOpenChange={setCatchOpen}
        title="Dripper Flow Check"
        description="Catch 1 dripper in a cup during a timed shot to check for clogs."
        footer={
          <>
            <Button variant="outline" onClick={() => setCatchOpen(false)}>
              Close
            </Button>
            {catchResult ? (
              <Button onClick={() => handleCatch(true)}>
                Apply {catchResult.actual_lph} L/h
              </Button>
            ) : (
              <Button onClick={() => handleCatch(false)}>Calculate L/h</Button>
            )}
          </>
        }
      >
        <div className="space-y-3">
          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1">
              <Label className="text-xs">Zone</Label>
              <select
                value={catchZoneId}
                onChange={(e) => setCatchZoneId(Number(e.target.value))}
                className="h-9 w-full rounded-md border border-input bg-background px-2 text-sm"
              >
                {zones.map((z) => (
                  <option key={z.id} value={z.id}>
                    {z.name} ({z.dripper_flow_lph} L/h)
                  </option>
                ))}
              </select>
            </div>
            <div className="space-y-1">
              <Label className="text-xs">Duration</Label>
              <div className="flex gap-1">
                {[15, 30, 60].map((s) => (
                  <Button
                    key={s}
                    size="sm"
                    variant={catchSec === s ? "default" : "outline"}
                    onClick={() => setCatchSec(s)}
                    className="flex-1 px-0"
                  >
                    {s}s
                  </Button>
                ))}
              </div>
            </div>
          </div>
          <div className="space-y-1">
            <Label className="text-xs">Caught mL (from 1 emitter)</Label>
            <Input
              type="number"
              step={0.5}
              value={caughtMl}
              onChange={(e) => setCaughtMl(e.target.value)}
            />
          </div>
          {catchResult && (
            <div className="rounded-lg border p-3 bg-muted/30 flex items-center justify-between text-sm tabular-nums">
              <span>
                Measured: <strong>{catchResult.actual_lph} L/h</strong>
              </span>
              <Badge
                variant={
                  catchResult.status === "ok"
                    ? "success"
                    : catchResult.status === "clogged"
                      ? "destructive"
                      : "warning"
                }
              >
                {catchResult.status.toUpperCase()} ({catchResult.variance_pct >= 0 ? "+" : ""}
                {catchResult.variance_pct}%)
              </Badge>
            </div>
          )}
        </div>
      </Dialog>

      {/* Optional 2-Field Probe Drift Check */}
      <Dialog
        open={runoffOpen}
        onOpenChange={setRunoffOpen}
        title="Check Probe Drift"
        description="Optional: punch in a handheld EC/pH reading to compare against the inline probe."
        footer={
          <>
            <Button variant="outline" onClick={() => setRunoffOpen(false)}>
              Cancel
            </Button>
            <Button onClick={saveQuickRunoff}>Compare & Save</Button>
          </>
        }
      >
        <form onSubmit={saveQuickRunoff} className="space-y-3">
          <div className="space-y-1">
            <Label className="text-xs">Zone</Label>
            <select
              value={runoffZoneId}
              onChange={(e) => setRunoffZoneId(Number(e.target.value))}
              className="h-9 w-full rounded-md border border-input bg-background px-2 text-sm"
            >
              {zones.map((z) => (
                <option key={z.id} value={z.id}>
                  {z.name} (probe {z.live.ec?.toFixed(2) ?? "—"} mS)
                </option>
              ))}
            </select>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1">
              <Label className="text-xs">Handheld EC (mS)</Label>
              <Input
                type="number"
                step={0.05}
                placeholder="e.g. 4.8"
                value={runoffEc}
                onChange={(e) => setRunoffEc(e.target.value)}
              />
            </div>
            <div className="space-y-1">
              <Label className="text-xs">Handheld pH</Label>
              <Input
                type="number"
                step={0.05}
                placeholder="e.g. 5.9"
                value={runoffPh}
                onChange={(e) => setRunoffPh(e.target.value)}
              />
            </div>
          </div>
        </form>
      </Dialog>
    </div>
  );
}
