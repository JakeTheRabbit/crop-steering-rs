import * as React from "react";
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  FlaskConical,
  Radar,
  RotateCcw,
  ShieldAlert,
  Sparkles,
} from "lucide-react";
import {
  Bar,
  CartesianGrid,
  ComposedChart,
  Line,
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
import type {
  OverviewResponse,
  TwinResult,
  ZoneHealthRadar,
  ZoneParams,
} from "@/lib/types";

interface TwinLabPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function TwinLabPage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: TwinLabPageProps) {
  const bundle =
    overview.rooms.find((b) => b.room.id === selectedRoomId) ??
    overview.rooms[0];

  const [zoneId, setZoneId] = React.useState<number>(
    bundle?.zones[0]?.id ?? 1,
  );
  const zone =
    bundle?.zones.find((z) => z.id === zoneId) ?? bundle?.zones[0] ?? null;

  const [draft, setDraft] = React.useState<ZoneParams | null>(
    zone ? structuredClone(zone.params) : null,
  );
  const [twin, setTwin] = React.useState<TwinResult | null>(null);
  const [simulating, setSimulating] = React.useState(false);
  const [promoteOpen, setPromoteOpen] = React.useState(false);
  const [promoting, setPromoting] = React.useState(false);

  const [radarZones, setRadarZones] = React.useState<ZoneHealthRadar[]>([]);
  const [roomHealth, setRoomHealth] = React.useState<number>(100);

  // Reset draft when switching room or zone
  React.useEffect(() => {
    if (!bundle) return;
    const z = bundle.zones.find((x) => x.id === zoneId) ?? bundle.zones[0];
    if (z) {
      if (z.id !== zoneId) setZoneId(z.id);
      setDraft(structuredClone(z.params));
    }
  }, [bundle?.room.id, zoneId]);

  // Load room Plant Stress & Mass-Balance Radar
  const loadRadar = React.useCallback(async () => {
    if (!bundle) return;
    try {
      const res = await api.roomRadar(bundle.room.id);
      setRadarZones(res.zones);
      setRoomHealth(res.room_health_score);
    } catch {
      setRadarZones([]);
    }
  }, [bundle?.room.id]);

  React.useEffect(() => {
    loadRadar();
  }, [loadRadar]);

  // Auto-run Digital Twin whenever draft changes
  React.useEffect(() => {
    if (!bundle || !zone || !draft) return;
    let cancelled = false;
    const timer = setTimeout(async () => {
      setSimulating(true);
      try {
        const res = await api.simulateZone(bundle.room.id, zone.id, draft);
        if (!cancelled) setTwin(res.result);
      } catch {
        // ignore transient errors while typing
      } finally {
        if (!cancelled) setSimulating(false);
      }
    }, 120);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [bundle?.room.id, zone?.id, draft]);

  if (!bundle || !zone || !draft) return null;

  function patchDraft<K extends keyof ZoneParams>(key: K, val: ZoneParams[K]) {
    setDraft((prev) => (prev ? { ...prev, [key]: val } : prev));
  }

  function applyPreset(kind: "live" | "generative" | "vegetative" | "flush") {
    const base = structuredClone(zone!.params);
    if (kind === "generative") {
      base.p1_target = Math.max(55, base.p1_target - 2);
      base.p2_threshold = Math.max(48, base.p2_threshold - 5);
      base.dryback_target = Math.min(45, base.dryback_target + 10);
      base.p2_shot_size = 2.5;
      base.ec_target_p2 = Number((base.ec_target_p2 + 0.6).toFixed(1));
    } else if (kind === "vegetative") {
      base.p1_target = Math.min(base.field_capacity - 2, base.p1_target + 2);
      base.p2_threshold = Math.min(base.p1_target - 3, base.p2_threshold + 3);
      base.dryback_target = Math.max(12, base.dryback_target - 6);
      base.p2_shot_size = 4.0;
    } else if (kind === "flush") {
      base.p2_shot_size = 5.0;
      base.ec_target_p2 = Math.max(2.5, Number((base.ec_target_p2 - 1.2).toFixed(1)));
      base.p2_threshold = Math.min(base.p1_target - 2, base.p2_threshold + 2);
    }
    setDraft(base);
  }

  async function confirmPromote() {
    if (!draft) return;
    setPromoting(true);
    try {
      await api.patchZoneParams(bundle.room.id, zone.id, draft);
      onNotify(`Promoted simulated targets to ${zone.name} (reversible in Audit Log)`);
      setPromoteOpen(false);
      onRefresh();
      loadRadar();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to apply targets");
    } finally {
      setPromoting(false);
    }
  }

  const base = twin?.baseline;
  const prop = twin?.proposed;
  const volDelta =
    base && prop ? Number((prop.sim_daily_vol_l - base.sim_daily_vol_l).toFixed(2)) : 0;
  const ecDelta =
    base && prop ? Number((prop.sim_end_ec - base.sim_end_ec).toFixed(2)) : 0;

  return (
    <div className="space-y-6">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <FlaskConical className="h-5 w-5 text-primary" />
            Digital Twin & Stress Radar · {bundle.room.name}
          </h1>
          <p className="text-sm text-muted-foreground">
            Backtest strategy changes against 24h room telemetry in pure Rust before touching a single valve, and inspect biological & plumbing anomalies.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <select
            value={zone.id}
            onChange={(e) => setZoneId(Number(e.target.value))}
            className="h-9 rounded-md border border-input bg-background px-3 text-sm font-medium focus:outline-none focus:ring-2 focus:ring-ring"
          >
            {bundle.zones.map((z) => (
              <option key={z.id} value={z.id}>
                Zone {z.id} · {z.name}
              </option>
            ))}
          </select>
          <Button size="sm" onClick={() => setPromoteOpen(true)}>
            <Sparkles className="h-4 w-4" /> Promote to Live Targets
          </Button>
        </div>
      </div>

      {/* Digital Twin Workbench */}
      <div className="grid gap-4 lg:grid-cols-12">
        {/* Controls Column */}
        <Card className="lg:col-span-4">
          <CardHeader className="pb-3">
            <div className="flex items-center justify-between">
              <CardTitle className="text-base">What-If Parameters</CardTitle>
              <Button
                variant="ghost"
                size="sm"
                className="h-7 px-2 text-xs"
                onClick={() => applyPreset("live")}
              >
                <RotateCcw className="h-3 w-3" /> Reset
              </Button>
            </div>
            <CardDescription>
              Adjust setpoints to replay the last 24h through <code className="font-mono">decide()</code>.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="flex flex-wrap gap-1.5">
              <Button
                variant="outline"
                size="sm"
                className="h-7 text-xs"
                onClick={() => applyPreset("generative")}
              >
                Generative Push
              </Button>
              <Button
                variant="outline"
                size="sm"
                className="h-7 text-xs"
                onClick={() => applyPreset("vegetative")}
              >
                Vegetative Bulk
              </Button>
              <Button
                variant="outline"
                size="sm"
                className="h-7 text-xs"
                onClick={() => applyPreset("flush")}
              >
                EC Flush Relief
              </Button>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1">
                <Label className="text-xs">P1 Target (% VWC)</Label>
                <Input
                  type="number"
                  step={0.5}
                  value={draft.p1_target}
                  onChange={(e) => patchDraft("p1_target", Number(e.target.value))}
                />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">P2 Re-water (% VWC)</Label>
                <Input
                  type="number"
                  step={0.5}
                  value={draft.p2_threshold}
                  onChange={(e) => patchDraft("p2_threshold", Number(e.target.value))}
                />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">P2 Shot Size (%)</Label>
                <Input
                  type="number"
                  step={0.5}
                  value={draft.p2_shot_size}
                  onChange={(e) => patchDraft("p2_shot_size", Number(e.target.value))}
                />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Dryback Target (%)</Label>
                <Input
                  type="number"
                  step={1}
                  value={draft.dryback_target}
                  onChange={(e) => patchDraft("dryback_target", Number(e.target.value))}
                />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">P2 EC Target (mS)</Label>
                <Input
                  type="number"
                  step={0.2}
                  value={draft.ec_target_p2}
                  onChange={(e) => patchDraft("ec_target_p2", Number(e.target.value))}
                />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Max Daily Cap (L)</Label>
                <Input
                  type="number"
                  step={1}
                  value={draft.max_daily_volume}
                  onChange={(e) => patchDraft("max_daily_volume", Number(e.target.value))}
                />
              </div>
            </div>

            {prop && prop.warnings.length > 0 && (
              <div className="rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 space-y-1 text-xs">
                <p className="font-medium text-amber-600 dark:text-amber-400 flex items-center gap-1.5">
                  <AlertTriangle className="h-3.5 w-3.5" /> Engine Safety Notes
                </p>
                {prop.warnings.map((w, i) => (
                  <p key={i} className="text-muted-foreground">
                    • {w}
                  </p>
                ))}
              </div>
            )}
          </CardContent>
        </Card>

        {/* Chart & KPI Diff Column */}
        <Card className="lg:col-span-8">
          <CardHeader className="pb-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <CardTitle className="text-base">
                  Actual vs. Simulated 24h Curve · {zone.name}
                </CardTitle>
                <CardDescription>
                  Dashed zinc = actual recorded VWC · Solid blue = simulated VWC · Amber = simulated EC · Bars = simulated shots (L)
                </CardDescription>
              </div>
              <Badge variant={simulating ? "secondary" : "info"}>
                {simulating ? "Simulating..." : "Pure Rust Twin (<5ms)"}
              </Badge>
            </div>
          </CardHeader>
          <CardContent className="space-y-4">
            {/* Baseline vs Proposed Diff Strip */}
            {base && prop && (
              <div className="grid gap-3 sm:grid-cols-4 tabular-nums">
                <div className="rounded-lg border p-3">
                  <p className="text-[11px] text-muted-foreground">Daily Water</p>
                  <div className="mt-1 flex items-baseline gap-1.5">
                    <span className="text-lg font-semibold">
                      {prop.sim_daily_vol_l.toFixed(1)} L
                    </span>
                    <span
                      className={`text-xs font-medium ${
                        volDelta > 0
                          ? "text-sky-500"
                          : volDelta < 0
                            ? "text-amber-500"
                            : "text-muted-foreground"
                      }`}
                    >
                      {volDelta >= 0 ? `+${volDelta}` : volDelta} L
                    </span>
                  </div>
                  <p className="text-[11px] text-muted-foreground">
                    {prop.sim_ml_per_plant} mL/plant · {prop.sim_shots} shots
                  </p>
                </div>

                <div className="rounded-lg border p-3">
                  <p className="text-[11px] text-muted-foreground">Overnight Dryback</p>
                  <div className="mt-1 flex items-baseline gap-1.5">
                    <span className="text-lg font-semibold">
                      {prop.sim_overnight_dryback_pct.toFixed(1)}%
                    </span>
                    <span className="text-xs text-muted-foreground">
                      (base {base.sim_overnight_dryback_pct.toFixed(1)}%)
                    </span>
                  </div>
                  <p className="text-[11px] text-muted-foreground">
                    Target {draft.dryback_target}%
                  </p>
                </div>

                <div className="rounded-lg border p-3">
                  <p className="text-[11px] text-muted-foreground">Projected End EC</p>
                  <div className="mt-1 flex items-baseline gap-1.5">
                    <span className="text-lg font-semibold">
                      {prop.sim_end_ec.toFixed(2)} mS
                    </span>
                    <span
                      className={`text-xs font-medium ${
                        ecDelta < 0
                          ? "text-emerald-500"
                          : ecDelta > 0
                            ? "text-amber-500"
                            : "text-muted-foreground"
                      }`}
                    >
                      {ecDelta >= 0 ? `+${ecDelta}` : ecDelta}
                    </span>
                  </div>
                  <p className="text-[11px] text-muted-foreground">
                    End VWC {prop.sim_end_vwc.toFixed(1)}%
                  </p>
                </div>

                <div className="rounded-lg border p-3">
                  <p className="text-[11px] text-muted-foreground">Safety Guardrails</p>
                  <div className="mt-1.5 flex flex-wrap gap-1">
                    {!prop.hit_daily_cap && !prop.hit_rescue_floor ? (
                      <Badge variant="success">Clean Pass</Badge>
                    ) : null}
                    {prop.hit_daily_cap && (
                      <Badge variant="warning">Hit Daily Cap</Badge>
                    )}
                    {prop.hit_rescue_floor && (
                      <Badge variant="destructive">Rescue Floor</Badge>
                    )}
                    {prop.triggered_ec_flush && (
                      <Badge variant="info">EC Dilute</Badge>
                    )}
                  </div>
                </div>
              </div>
            )}

            {/* Overlay Chart */}
            <div className="h-72 w-full">
              {twin && twin.points.length > 0 ? (
                <ResponsiveContainer width="100%" height="100%">
                  <ComposedChart
                    data={twin.points}
                    margin={{ top: 10, right: 12, left: -12, bottom: 0 }}
                  >
                    <CartesianGrid
                      strokeDasharray="3 3"
                      className="stroke-border"
                      vertical={false}
                    />
                    <XAxis
                      dataKey="label"
                      tick={{ fontSize: 11 }}
                      className="fill-muted-foreground"
                      minTickGap={36}
                    />
                    <YAxis
                      yAxisId="vwc"
                      domain={[
                        Math.max(15, Math.floor(draft.p3_emergency_floor - 8)),
                        Math.min(100, Math.ceil(draft.field_capacity + 8)),
                      ]}
                      tick={{ fontSize: 11 }}
                      unit="%"
                      className="fill-muted-foreground"
                    />
                    <YAxis
                      yAxisId="ec"
                      orientation="right"
                      domain={[0, Math.ceil(draft.max_ec + 1)]}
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
                    <ReferenceLine
                      yAxisId="vwc"
                      y={draft.p2_threshold}
                      stroke="#10b981"
                      strokeDasharray="3 3"
                    />
                    <ReferenceLine
                      yAxisId="vwc"
                      y={draft.p1_target}
                      stroke="#3b82f6"
                      strokeDasharray="3 3"
                    />
                    <Bar
                      yAxisId="ec"
                      dataKey="sim_shot_l"
                      name="Sim Shot (L)"
                      fill="#38bdf8"
                      fillOpacity={0.35}
                      barSize={8}
                    />
                    <Line
                      yAxisId="vwc"
                      type="monotone"
                      dataKey="actual_vwc"
                      name="Actual VWC (%)"
                      stroke="#71717a"
                      strokeDasharray="4 4"
                      strokeWidth={1.6}
                      dot={false}
                    />
                    <Line
                      yAxisId="vwc"
                      type="monotone"
                      dataKey="sim_vwc"
                      name="Simulated VWC (%)"
                      stroke="#2563eb"
                      strokeWidth={2.4}
                      dot={false}
                    />
                    <Line
                      yAxisId="ec"
                      type="monotone"
                      dataKey="sim_ec"
                      name="Simulated EC (mS)"
                      stroke="#d97706"
                      strokeWidth={1.8}
                      dot={false}
                    />
                  </ComposedChart>
                </ResponsiveContainer>
              ) : (
                <div className="flex h-full items-center justify-center rounded-lg border border-dashed text-sm text-muted-foreground">
                  Running 24h digital twin replay...
                </div>
              )}
            </div>
          </CardContent>
        </Card>
      </div>

      {/* Plant Stress & Hardware Anomaly Radar */}
      <Card>
        <CardHeader className="pb-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="text-base flex items-center gap-2">
                <Radar className="h-4 w-4 text-primary" />
                Plant Stress, Hardware Anomaly & Salt Mass-Balance Radar
              </CardTitle>
              <CardDescription>
                Real-time detectors for stomatal closure under high VPD, overnight weeping solenoids, hydrophobic channeling, probe drift, and virtual runoff/salt balance.
              </CardDescription>
            </div>
            <Badge
              variant={
                roomHealth >= 90
                  ? "success"
                  : roomHealth >= 70
                    ? "warning"
                    : "destructive"
              }
              className="text-sm px-3 py-1 tabular-nums"
            >
              Room Health {roomHealth} / 100
            </Badge>
          </div>
        </CardHeader>
        <CardContent className="grid gap-4 md:grid-cols-2">
          {radarZones.map((rz) => (
            <div
              key={rz.zone_id}
              className="rounded-xl border p-4 space-y-3 bg-card/50"
            >
              <div className="flex items-center justify-between gap-2">
                <div>
                  <p className="font-semibold text-sm">{rz.zone_name}</p>
                  <p className="text-xs text-muted-foreground">
                    Zone {rz.zone_id} ·{" "}
                    {rz.findings.length === 0
                      ? "All biological & plumbing checks clear"
                      : `${rz.findings.length} active signal${rz.findings.length === 1 ? "" : "s"}`}
                  </p>
                </div>
                <Badge
                  variant={
                    rz.status === "healthy"
                      ? "success"
                      : rz.status === "watch"
                        ? "warning"
                        : "destructive"
                  }
                  className="tabular-nums"
                >
                  {rz.health_score}/100
                </Badge>
              </div>

              {/* Virtual Runoff & Salt Mass-Balance Strip */}
              <div className="grid grid-cols-3 gap-2 text-xs tabular-nums">
                <div className="rounded-md bg-muted/60 p-2">
                  <span className="text-muted-foreground block">Est. Runoff</span>
                  <strong>{rz.mass_balance.estimated_runoff_pct.toFixed(1)}%</strong>
                </div>
                <div className="rounded-md bg-muted/60 p-2">
                  <span className="text-muted-foreground block">Salt In / Out</span>
                  <strong>
                    {rz.mass_balance.salt_in_g_est}g / {rz.mass_balance.salt_out_g_est}g
                  </strong>
                </div>
                <div className="rounded-md bg-muted/60 p-2">
                  <span className="text-muted-foreground block">Net Salt</span>
                  <strong className="capitalize">
                    {rz.mass_balance.net_salt_balance_g >= 0 ? "+" : ""}
                    {rz.mass_balance.net_salt_balance_g}g ({rz.mass_balance.status})
                  </strong>
                </div>
              </div>

              {/* Findings */}
              {rz.findings.length === 0 ? (
                <div className="flex items-center gap-2 text-xs text-emerald-600 dark:text-emerald-400">
                  <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
                  Uptake matches VPD, zero overnight valve weep, emitters & probes aligned.
                </div>
              ) : (
                <div className="space-y-2">
                  {rz.findings.map((f, idx) => (
                    <div
                      key={idx}
                      className="rounded-lg border p-2.5 text-xs space-y-1 bg-background"
                    >
                      <div className="flex items-center gap-1.5 font-medium">
                        {f.severity === "critical" ? (
                          <ShieldAlert className="h-3.5 w-3.5 text-red-500 shrink-0" />
                        ) : (
                          <Activity className="h-3.5 w-3.5 text-amber-500 shrink-0" />
                        )}
                        <span>{f.title}</span>
                      </div>
                      <p className="text-muted-foreground">{f.detail}</p>
                    </div>
                  ))}
                </div>
              )}
            </div>
          ))}
        </CardContent>
      </Card>

      {/* Confirm Promote Simulated Targets */}
      <Dialog
        open={promoteOpen}
        onOpenChange={setPromoteOpen}
        title={`Promote Simulated Targets to ${zone.name}?`}
        description="Writes your backtested Digital Twin parameters to live zone targets. Every change is saved to the Audit Log with 1-click revert."
        footer={
          <>
            <Button variant="outline" onClick={() => setPromoteOpen(false)}>
              Cancel
            </Button>
            <Button onClick={confirmPromote} disabled={promoting}>
              <ArrowRight className="h-4 w-4" />
              {promoting ? "Applying..." : "Confirm & Apply Targets"}
            </Button>
          </>
        }
      >
        <div className="grid grid-cols-2 gap-2 text-xs tabular-nums">
          <div className="rounded-md border p-2">
            P1 Target: <strong>{zone.params.p1_target}% → {draft.p1_target}%</strong>
          </div>
          <div className="rounded-md border p-2">
            P2 Re-water: <strong>{zone.params.p2_threshold}% → {draft.p2_threshold}%</strong>
          </div>
          <div className="rounded-md border p-2">
            P2 Shot Size: <strong>{zone.params.p2_shot_size}% → {draft.p2_shot_size}%</strong>
          </div>
          <div className="rounded-md border p-2">
            Dryback Target: <strong>{zone.params.dryback_target}% → {draft.dryback_target}%</strong>
          </div>
          <div className="rounded-md border p-2">
            P2 EC Target: <strong>{zone.params.ec_target_p2} → {draft.ec_target_p2} mS</strong>
          </div>
          <div className="rounded-md border p-2">
            Daily Cap: <strong>{zone.params.max_daily_volume} → {draft.max_daily_volume} L</strong>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
