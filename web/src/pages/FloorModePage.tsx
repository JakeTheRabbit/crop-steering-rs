import * as React from "react";
import {
  CheckCircle2,
  ClipboardCheck,
  Copy,
  Droplets,
  Gauge,
  Play,
  Smartphone,
  Wrench,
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
import { api } from "@/lib/api";
import type {
  CatchTestResult,
  OverviewResponse,
  SpotCheckRecord,
} from "@/lib/types";
import { fmtDateTime } from "@/lib/utils";

interface FloorModePageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  initialZoneId?: number | null;
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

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

  const [zoneId, setZoneId] = React.useState<number>(
    initialZoneId ?? bundle?.zones[0]?.id ?? 1,
  );
  const zone =
    bundle?.zones.find((z) => z.id === zoneId) ?? bundle?.zones[0] ?? null;

  // Catch Test state
  const [catchDuration, setCatchDuration] = React.useState(30);
  const [measuredMl, setMeasuredMl] = React.useState("10.0");
  const [catchResult, setCatchResult] = React.useState<CatchTestResult | null>(
    null,
  );
  const [testShotDialog, setTestShotDialog] = React.useState(false);
  const [firingShot, setFiringShot] = React.useState(false);
  const [applyingFlow, setApplyingFlow] = React.useState(false);

  // Runoff Spot-Check state
  const [runoffPh, setRunoffPh] = React.useState("5.90");
  const [runoffEc, setRunoffEc] = React.useState("4.95");
  const [runoffPct, setRunoffPct] = React.useState("12");
  const [spotNote, setSpotNote] = React.useState("");
  const [spotChecks, setSpotChecks] = React.useState<SpotCheckRecord[]>([]);
  const [savingSpot, setSavingSpot] = React.useState(false);

  React.useEffect(() => {
    if (!bundle) return;
    if (!bundle.zones.some((z) => z.id === zoneId) && bundle.zones[0]) {
      setZoneId(bundle.zones[0].id);
    }
  }, [bundle?.room.id]);

  const loadSpots = React.useCallback(async () => {
    if (!bundle) return;
    try {
      const res = await api.listSpotChecks(bundle.room.id);
      setSpotChecks(res.spot_checks);
    } catch {
      setSpotChecks([]);
    }
  }, [bundle?.room.id]);

  React.useEffect(() => {
    loadSpots();
  }, [loadSpots]);

  if (!bundle || !zone) return null;

  async function fireCatchShot() {
    setFiringShot(true);
    try {
      await api.runTestShot(bundle.room.id, zone.id, catchDuration);
      onNotify(`Ran ${catchDuration}s catch-test shot on ${zone.name} — enter caught mL below.`);
      setTestShotDialog(false);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Test shot failed");
    } finally {
      setFiringShot(false);
    }
  }

  async function evaluateCatch(applyToZone: boolean) {
    const ml = Number(measuredMl);
    if (!Number.isFinite(ml) || ml <= 0) {
      onNotify("Enter measured mL caught from 1 dripper");
      return;
    }
    setApplyingFlow(applyToZone);
    try {
      const res = await api.runCatchTest(bundle.room.id, zone.id, {
        measured_ml: ml,
        duration_s: catchDuration,
        apply_to_zone: applyToZone,
      });
      setCatchResult(res.result);
      if (res.applied) {
        onNotify(
          `Updated ${zone.name} dripper flow to ${res.result.actual_lph} L/h`,
        );
        onRefresh();
      }
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Catch test failed");
    } finally {
      setApplyingFlow(false);
    }
  }

  async function submitSpotCheck(e: React.FormEvent) {
    e.preventDefault();
    setSavingSpot(true);
    try {
      const res = await api.recordSpotCheck(bundle.room.id, zone.id, {
        runoff_ph: runoffPh ? Number(runoffPh) : null,
        runoff_ec: runoffEc ? Number(runoffEc) : null,
        runoff_pct: runoffPct ? Number(runoffPct) : null,
        note: spotNote.trim(),
      });
      const drift = res.spot_check.drift_ec;
      onNotify(
        drift !== null && Math.abs(drift) >= 0.7
          ? `Logged spot-check — probe drift ${drift >= 0 ? "+" : ""}${drift} mS flagged on Radar!`
          : `Logged runoff spot-check for ${zone.name}`,
      );
      setSpotNote("");
      loadSpots();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to save spot-check");
    } finally {
      setSavingSpot(false);
    }
  }

  function copyBenchLink() {
    const url = `${window.location.origin}${window.location.pathname}?page=floor&room=${encodeURIComponent(bundle.room.id)}&zone=${zone.id}`;
    navigator.clipboard?.writeText(url);
    onNotify("Copied QR / bench deep-link URL to clipboard");
  }

  return (
    <div className="space-y-6">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <Smartphone className="h-5 w-5 text-primary" />
            Floor Mode · Walk-the-Room Companion
          </h1>
          <p className="text-sm text-muted-foreground">
            Thumb-friendly bench workflows: 30s emitter catch tests, handheld runoff EC/pH spot checks, and live probe drift validation.
          </p>
        </div>

        <Button variant="outline" size="sm" onClick={copyBenchLink}>
          <Copy className="h-4 w-4" /> Copy Bench QR Link
        </Button>
      </div>

      {/* Big Thumb-Friendly Zone Strip (horizontal swipe on mobile) */}
      <div className="flex overflow-x-auto lg:flex-wrap gap-2 pb-1 -mx-1 px-1 snap-x">
        {bundle.zones.map((z) => {
          const active = z.id === zone.id;
          return (
            <button
              key={z.id}
              type="button"
              onClick={() => {
                setZoneId(z.id);
                setCatchResult(null);
              }}
              className={`flex shrink-0 snap-start items-center gap-2.5 rounded-xl border px-3.5 py-2.5 sm:px-4 sm:py-3 text-left transition-colors cursor-pointer ${
                active
                  ? "border-primary bg-primary/10 text-foreground"
                  : "bg-card hover:bg-accent/60 text-muted-foreground"
              }`}
            >
              <div>
                <p className="text-sm font-semibold text-foreground">{z.name}</p>
                <p className="text-xs tabular-nums">
                  {z.live.vwc?.toFixed(1) ?? "—"}% VWC · {z.live.ec?.toFixed(2) ?? "—"} mS ·{" "}
                  {z.dripper_flow_lph} L/h
                </p>
              </div>
              <Badge variant={active ? "info" : "outline"}>{z.live.phase}</Badge>
            </button>
          );
        })}
      </div>

      {/* Two Bench Workflows */}
      <div className="grid gap-4 lg:grid-cols-2">
        {/* Workflow 1: Guided 30s Emitter Catch Test */}
        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <Gauge className="h-4 w-4 text-primary" />
              Guided Emitter Catch Test · {zone.name}
            </CardTitle>
            <CardDescription>
              Hold a graduated cup under 1 emitter, run a {catchDuration}s shot, and verify true flow vs configured{" "}
              <strong>{zone.dripper_flow_lph} L/h</strong> spec.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="flex flex-wrap items-center gap-2">
              {[15, 30, 60].map((sec) => (
                <Button
                  key={sec}
                  size="sm"
                  variant={catchDuration === sec ? "default" : "outline"}
                  onClick={() => setCatchDuration(sec)}
                >
                  {sec}s
                </Button>
              ))}
              <Button
                size="sm"
                variant="secondary"
                className="ml-auto"
                onClick={() => setTestShotDialog(true)}
              >
                <Play className="h-4 w-4" /> Trigger {catchDuration}s Shot
              </Button>
            </div>

            <div className="grid grid-cols-2 gap-3 items-end">
              <div className="space-y-1">
                <Label>Caught Volume (mL / 1 dripper)</Label>
                <Input
                  type="number"
                  step={0.5}
                  min={1}
                  value={measuredMl}
                  onChange={(e) => setMeasuredMl(e.target.value)}
                  className="h-11 text-base font-medium tabular-nums"
                />
              </div>
              <Button
                className="h-11"
                onClick={() => evaluateCatch(false)}
              >
                <Droplets className="h-4 w-4" /> Calculate True L/h
              </Button>
            </div>

            <p className="text-xs text-muted-foreground tabular-nums">
              Expected for {zone.dripper_flow_lph} L/h in {catchDuration}s:{" "}
              <strong>
                {((zone.dripper_flow_lph * 1000 * catchDuration) / 3600).toFixed(1)} mL
              </strong>{" "}
              per emitter.
            </p>

            {catchResult && (
              <div className="rounded-xl border p-4 space-y-3 bg-muted/30">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="text-xs text-muted-foreground">Measured Emitter Flow</p>
                    <p className="text-2xl font-bold tabular-nums">
                      {catchResult.actual_lph} L/h
                    </p>
                  </div>
                  <Badge
                    variant={
                      catchResult.status === "ok"
                        ? "success"
                        : catchResult.status === "clogged"
                          ? "destructive"
                          : "warning"
                    }
                    className="uppercase"
                  >
                    {catchResult.status} ({catchResult.variance_pct >= 0 ? "+" : ""}
                    {catchResult.variance_pct}%)
                  </Badge>
                </div>
                <p className="text-xs text-muted-foreground">{catchResult.note}</p>
                <Button
                  size="sm"
                  className="w-full"
                  disabled={applyingFlow}
                  onClick={() => evaluateCatch(true)}
                >
                  <Wrench className="h-4 w-4" />
                  {applyingFlow
                    ? "Updating Zone..."
                    : `Update ${zone.name} to ${catchResult.actual_lph} L/h`}
                </Button>
              </div>
            )}
          </CardContent>
        </Card>

        {/* Workflow 2: Handheld Runoff Spot-Check */}
        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <ClipboardCheck className="h-4 w-4 text-primary" />
              Handheld Runoff Spot-Check · {zone.name}
            </CardTitle>
            <CardDescription>
              Log manual Bluelab / tray runoff readings. Inline probe currently reads{" "}
              <strong className="tabular-nums">{zone.live.ec?.toFixed(2) ?? "—"} mS/cm</strong> — drift ≥ 0.70 mS alerts the Radar.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <form onSubmit={submitSpotCheck} className="space-y-4">
              <div className="grid grid-cols-3 gap-3">
                <div className="space-y-1">
                  <Label>Runoff pH</Label>
                  <Input
                    type="number"
                    step={0.05}
                    value={runoffPh}
                    onChange={(e) => setRunoffPh(e.target.value)}
                    className="h-11 text-base tabular-nums"
                  />
                </div>
                <div className="space-y-1">
                  <Label>Runoff EC (mS)</Label>
                  <Input
                    type="number"
                    step={0.05}
                    value={runoffEc}
                    onChange={(e) => setRunoffEc(e.target.value)}
                    className="h-11 text-base tabular-nums"
                  />
                </div>
                <div className="space-y-1">
                  <Label>Runoff %</Label>
                  <Input
                    type="number"
                    step={1}
                    value={runoffPct}
                    onChange={(e) => setRunoffPct(e.target.value)}
                    className="h-11 text-base tabular-nums"
                  />
                </div>
              </div>

              <div className="space-y-1">
                <Label>Bench Observation (optional)</Label>
                <Input
                  placeholder="e.g. Clean roots, tray drain matched Teros probe"
                  value={spotNote}
                  onChange={(e) => setSpotNote(e.target.value)}
                />
              </div>

              <Button type="submit" className="w-full h-11" disabled={savingSpot}>
                <CheckCircle2 className="h-4 w-4" />
                {savingSpot ? "Saving Spot-Check..." : "Log Runoff Spot-Check"}
              </Button>
            </form>
          </CardContent>
        </Card>
      </div>

      {/* Recent Spot-Checks Table */}
      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">
            Recent Floor Spot-Checks & Probe Drift Log · {bundle.room.name}
          </CardTitle>
        </CardHeader>
        <CardContent className="overflow-x-auto">
          {spotChecks.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted-foreground">
              No manual runoff spot-checks logged yet for this room.
            </p>
          ) : (
            <table className="w-full text-sm">
              <thead>
                <tr className="border-b text-left text-xs text-muted-foreground">
                  <th className="py-2 pr-4 font-medium">Time</th>
                  <th className="py-2 pr-4 font-medium">Zone</th>
                  <th className="py-2 pr-4 font-medium text-right">Runoff pH</th>
                  <th className="py-2 pr-4 font-medium text-right">Manual EC</th>
                  <th className="py-2 pr-4 font-medium text-right">Inline EC</th>
                  <th className="py-2 pr-4 font-medium text-right">Probe Drift</th>
                  <th className="py-2 font-medium">Notes</th>
                </tr>
              </thead>
              <tbody className="divide-y tabular-nums">
                {spotChecks.map((sc) => {
                  const highDrift =
                    sc.drift_ec !== null && Math.abs(sc.drift_ec) >= 0.7;
                  return (
                    <tr key={sc.id}>
                      <td className="py-2.5 pr-4 text-xs text-muted-foreground whitespace-nowrap">
                        {fmtDateTime(sc.at)}
                      </td>
                      <td className="py-2.5 pr-4 font-medium whitespace-nowrap">
                        {sc.zone_name}
                      </td>
                      <td className="py-2.5 pr-4 text-right">
                        {sc.runoff_ph?.toFixed(2) ?? "—"}
                      </td>
                      <td className="py-2.5 pr-4 text-right font-medium">
                        {sc.runoff_ec?.toFixed(2) ?? "—"} mS
                      </td>
                      <td className="py-2.5 pr-4 text-right text-muted-foreground">
                        {sc.inline_ec_at_time?.toFixed(2) ?? "—"} mS
                      </td>
                      <td className="py-2.5 pr-4 text-right">
                        {sc.drift_ec !== null ? (
                          <Badge variant={highDrift ? "warning" : "success"}>
                            {sc.drift_ec >= 0 ? "+" : ""}
                            {sc.drift_ec.toFixed(2)} mS
                          </Badge>
                        ) : (
                          "—"
                        )}
                      </td>
                      <td className="py-2.5 text-xs text-muted-foreground max-w-xs truncate">
                        {sc.note || "—"}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </CardContent>
      </Card>

      {/* Confirm Catch Test Shot Dialog */}
      <Dialog
        open={testShotDialog}
        onOpenChange={setTestShotDialog}
        title={`Run ${catchDuration}s Catch-Test Shot · ${zone.name}?`}
        description="Opens pump, main line, and zone solenoid with full switch readback verification so you can measure emitter output in a graduated cup."
        footer={
          <>
            <Button variant="outline" onClick={() => setTestShotDialog(false)}>
              Cancel
            </Button>
            <Button onClick={fireCatchShot} disabled={firingShot}>
              <Play className="h-4 w-4" />
              {firingShot ? "Running..." : `Confirm ${catchDuration}s Shot`}
            </Button>
          </>
        }
      >
        <p className="text-xs text-muted-foreground">
          Target valve: <code className="font-mono">{zone.valve_entity ?? "unmapped"}</code>.
        </p>
      </Dialog>
    </div>
  );
}
