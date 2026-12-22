import * as React from "react";
import {
  Activity,
  ArrowLeft,
  Award,
  CheckCircle2,
  Droplets,
  Play,
  Radar,
  ShieldAlert,
  ShieldCheck,
  XCircle,
} from "lucide-react";
import { ZoneDayChart } from "@/components/charts/ZoneDayChart";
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
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import type { ZoneDetailResponse, ZoneParams } from "@/lib/types";
import { fmtRelativeMin, fmtTime } from "@/lib/utils";

interface ZoneDetailPageProps {
  roomId: string;
  zoneId: number;
  onBack: () => void;
  onNotify: (msg: string) => void;
}

export function ZoneDetailPage({
  roomId,
  zoneId,
  onBack,
  onNotify,
}: ZoneDetailPageProps) {
  const [detail, setDetail] = React.useState<ZoneDetailResponse | null>(null);
  const [loading, setLoading] = React.useState(true);
  const [loadError, setLoadError] = React.useState<string | null>(null);
  const [testDialogOpen, setTestDialogOpen] = React.useState(false);
  const [testSeconds, setTestSeconds] = React.useState(30);
  const [firing, setFiring] = React.useState(false);
  const [showGolden, setShowGolden] = React.useState(true);
  const [kpiSheet, setKpiSheet] = React.useState<null | "vwc" | "ec" | "water" | "shot">(null);
  const [paramDraft, setParamDraft] = React.useState<ZoneParams | null>(null);
  const [savingParam, setSavingParam] = React.useState(false);

  function openKpi(kind: "vwc" | "ec" | "water" | "shot") {
    if (detail) setParamDraft(structuredClone(detail.zone.params));
    setKpiSheet(kind);
  }

  async function saveInlineParams(label: string) {
    if (!paramDraft) return;
    setSavingParam(true);
    try {
      await api.patchZoneParams(roomId, zoneId, paramDraft);
      onNotify(`Saved ${label} (reversible in Audit Log)`);
      setKpiSheet(null);
      load();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to save parameters");
    } finally {
      setSavingParam(false);
    }
  }

  const load = React.useCallback(async () => {
    try {
      const res = await api.zoneDetail(roomId, zoneId, 24);
      setDetail(res);
      setLoadError(null);
    } catch (e) {
      setLoadError(e instanceof Error ? e.message : "This zone could not be read");
    } finally {
      setLoading(false);
    }
  }, [roomId, zoneId]);

  React.useEffect(() => {
    load();
  }, [load]);

  if (loading || !detail) {
    return (
      <div className="py-12 text-center text-sm text-muted-foreground">
        {loadError ?? "Loading zone telemetry..."}
      </div>
    );
  }

  const { room, zone, telemetry, shots, gate_report, golden_run, radar } = detail;
  const goldenCurve = golden_run?.reference_curve ?? [];
  const goldenLatestVwc =
    goldenCurve.length > 0 ? goldenCurve[goldenCurve.length - 1][1] : null;
  const goldenDrift =
    zone.live.vwc !== null && goldenLatestVwc !== null
      ? Number((zone.live.vwc - goldenLatestVwc).toFixed(1))
      : null;

  async function toggleControl(patch: {
    enabled?: boolean;
    manual_override?: boolean;
    irrigation_mode?: "steering" | "timer";
  }) {
    try {
      await api.patchZoneControls(roomId, zoneId, patch);
      onNotify(`Updated ${zone.name} controls`);
      load();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Control update failed");
    }
  }

  async function confirmTestShot() {
    setFiring(true);
    try {
      const { shot } = await api.runTestShot(roomId, zoneId, testSeconds);
      onNotify(
        `Test shot completed: ${shot.duration_s}s (${shot.commanded_l.toFixed(2)} L)`,
      );
      setTestDialogOpen(false);
      load();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Test shot failed");
    } finally {
      setFiring(false);
    }
  }

  return (
    <div className="space-y-6">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-3">
          <Button variant="outline" size="sm" onClick={onBack}>
            <ArrowLeft className="h-4 w-4" /> Back
          </Button>
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-xl font-semibold tracking-tight">
                {zone.name}
              </h1>
              <Badge variant="info">{zone.live.phase}</Badge>
              <Badge variant="outline">{room.name}</Badge>
            </div>
            <p className="text-xs text-muted-foreground">
              {zone.plant_count} plants · {zone.substrate_l_per_plant} L/plant ·{" "}
              {zone.drippers_per_plant} × {zone.dripper_flow_lph} L/h drippers
            </p>
          </div>
        </div>

        <Button onClick={() => setTestDialogOpen(true)}>
          <Play className="h-4 w-4" /> Test Shot
        </Button>
      </div>

      {/* KPI Row (Every KPI card is tappable for visual band + in-situ editing!) */}
      <div className="grid grid-cols-2 gap-3 sm:gap-4 lg:grid-cols-4">
        <Card
          role="button"
          tabIndex={0}
          onClick={() => openKpi("vwc")}
          onKeyDown={(e) => e.key === "Enter" && openKpi("vwc")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3.5 sm:p-4">
            <p className="text-xs text-muted-foreground flex items-center justify-between">
              <span>Moisture (VWC)</span>
              <TapHint />
            </p>
            <p className="mt-1 text-xl sm:text-2xl font-semibold tabular-nums">
              {zone.live.vwc?.toFixed(1) ?? "—"}%
            </p>
            <p className="text-xs text-muted-foreground tabular-nums">
              {zone.live.peak_vwc > 0
                ? `Peak ${zone.live.peak_vwc.toFixed(1)}% · DB ${zone.live.dryback_pct.toFixed(1)}%`
                : "No peak read yet"}
            </p>
            {zone.live.room_avg && (
              <p className="text-xs text-muted-foreground tabular-nums">
                Room average. Own probe: {zone.live.own_vwc?.toFixed(1) ?? "no reading"}
              </p>
            )}
          </CardContent>
        </Card>
        <Card
          role="button"
          tabIndex={0}
          onClick={() => openKpi("ec")}
          onKeyDown={(e) => e.key === "Enter" && openKpi("ec")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3.5 sm:p-4">
            <p className="text-xs text-muted-foreground flex items-center justify-between">
              <span>Pore EC</span>
              <TapHint />
            </p>
            <p className="mt-1 text-xl sm:text-2xl font-semibold tabular-nums">
              {zone.live.ec?.toFixed(2) ?? "—"} mS
            </p>
            <p className="text-xs text-muted-foreground tabular-nums">
              Target {zone.params.ec_target_p2.toFixed(1)} · Max{" "}
              {zone.params.max_ec.toFixed(1)}
            </p>
          </CardContent>
        </Card>
        <Card
          role="button"
          tabIndex={0}
          onClick={() => openKpi("water")}
          onKeyDown={(e) => e.key === "Enter" && openKpi("water")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3.5 sm:p-4">
            <p className="text-xs text-muted-foreground flex items-center justify-between">
              <span>Water Today</span>
              <TapHint />
            </p>
            <p className="mt-1 text-xl sm:text-2xl font-semibold tabular-nums">
              {zone.live.daily_vol_l.toFixed(2)} L
            </p>
            <p className="text-xs text-muted-foreground tabular-nums">
              {zone.live.shot_count_today} shots ·{" "}
              {zone.live.last_shot_at && !zone.live.last_shot_is_anchor ? fmtRelativeMin(zone.live.minutes_since_shot) : "none yet"}
            </p>
          </CardContent>
        </Card>
        <Card
          role="button"
          tabIndex={0}
          onClick={() => openKpi("shot")}
          onKeyDown={(e) => e.key === "Enter" && openKpi("shot")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3.5 sm:p-4">
            <p className="text-xs text-muted-foreground flex items-center justify-between">
              <span>Next Routine Shot</span>
              <TapHint />
            </p>
            <p className="mt-1 text-xl sm:text-2xl font-semibold tabular-nums">
              {zone.live.next_shot_l.toFixed(2)} L
            </p>
            <p className="text-xs text-muted-foreground tabular-nums">
              {zone.live.next_shot_pct}% · {zone.live.next_shot_s}s
            </p>
          </CardContent>
        </Card>
      </div>

      {/* Inline Plant Stress Radar & Mass-Balance Strip */}
      {radar && (
        <Card>
          <CardContent className="p-4 flex flex-wrap items-center justify-between gap-4">
            <div className="flex items-center gap-3">
              <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-primary/10 text-primary">
                <Radar className="h-4 w-4" />
              </div>
              <div>
                <div className="flex items-center gap-2">
                  <p className="text-sm font-semibold">Zone Health Radar</p>
                  <Badge
                    variant={
                      radar.status === "healthy"
                        ? "success"
                        : radar.status === "watch"
                          ? "warning"
                          : "destructive"
                    }
                    className="tabular-nums"
                  >
                    {radar.health_score} / 100
                  </Badge>
                </div>
                <p className="text-xs text-muted-foreground">
                  {radar.findings.length === 0
                    ? "No stomatal stress, weeping valve, channeling, or probe drift detected."
                    : radar.findings.map((f) => f.title).join(" · ")}
                </p>
              </div>
            </div>
            <div className="flex flex-wrap items-center gap-4 text-xs tabular-nums">
              <div>
                <span className="text-muted-foreground block">Est. Runoff</span>
                <strong>{radar.mass_balance.estimated_runoff_pct.toFixed(1)}%</strong>
              </div>
              <div>
                <span className="text-muted-foreground block">Salt In / Out</span>
                <strong>
                  {radar.mass_balance.salt_in_g_est}g / {radar.mass_balance.salt_out_g_est}g
                </strong>
              </div>
              <div>
                <span className="text-muted-foreground block">Mass Balance</span>
                <Badge variant="outline" className="capitalize">
                  <Activity className="h-3 w-3 mr-1" />
                  {radar.mass_balance.net_salt_balance_g >= 0 ? "+" : ""}
                  {radar.mass_balance.net_salt_balance_g}g ({radar.mass_balance.status})
                </Badge>
              </div>
            </div>
          </CardContent>
        </Card>
      )}

      {/* 24h Day Chart */}
      <Card>
        <CardHeader className="pb-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="text-base">
                24-Hour VWC & Pore EC Curve
              </CardTitle>
              <CardDescription>
                Shaded green band shows P2 maintenance range ({zone.params.p2_threshold}%
                – {zone.params.p1_target}%). Dashed red line is field capacity (
                {zone.params.field_capacity}%).
              </CardDescription>
            </div>
            {golden_run && goldenCurve.length > 0 && (
              <div className="flex items-center gap-2">
                {showGolden && goldenDrift !== null && (
                  <Badge
                    variant={Math.abs(goldenDrift) <= 2.5 ? "success" : "warning"}
                    className="tabular-nums"
                  >
                    <Award className="h-3 w-3" />
                    {goldenDrift >= 0 ? `+${goldenDrift}` : goldenDrift}% vs Golden
                  </Badge>
                )}
                <Button
                  size="sm"
                  variant={showGolden ? "secondary" : "outline"}
                  className="h-7 text-xs"
                  onClick={() => setShowGolden((s) => !s)}
                >
                  <Award className="h-3.5 w-3.5 text-purple-500" />
                  {showGolden ? "Golden Ghost: ON" : "Overlay Golden Run"}
                </Button>
              </div>
            )}
          </div>
        </CardHeader>
        <CardContent>
          <ZoneDayChart
            zone={zone}
            telemetry={telemetry}
            goldenCurve={goldenCurve}
            showGolden={showGolden}
          />
        </CardContent>
      </Card>

      {/* Why / Next Action + Safety Guard Chain */}
      <div className="grid gap-4 lg:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle className="text-base">Why / Next Action</CardTitle>
            <CardDescription>{zone.live.last_reason}</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            {zone.live.waiting_for.length === 0 ? (
              <p className="text-sm text-muted-foreground">
                No pending phase transitions.
              </p>
            ) : (
              zone.live.waiting_for.map((cond, idx) => (
                <div
                  key={idx}
                  className="flex items-start justify-between gap-2 rounded-lg border p-3 text-sm"
                >
                  <div>
                    <div className="flex items-center gap-2">
                      <Badge variant={cond.shot ? "info" : "secondary"}>
                        {cond.shot ? "Shot" : `→ ${cond.to ?? "Phase"}`}
                      </Badge>
                      <span className="font-medium">
                        {cond.summary ?? cond.rule}
                      </span>
                    </div>
                    {cond.metric && (
                      <p className="mt-1 text-xs text-muted-foreground tabular-nums">
                        {cond.metric.toUpperCase()} {cond.op} {cond.value} (now{" "}
                        {cond.now ?? "—"})
                      </p>
                    )}
                  </div>
                  {cond.in_min !== undefined && (
                    <span className="text-xs font-medium text-muted-foreground tabular-nums shrink-0">
                      in {cond.in_min}m
                    </span>
                  )}
                </div>
              ))
            )}
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <div className="flex items-center justify-between">
              <div>
                <CardTitle className="text-base">Safety Guard Chain</CardTitle>
                <CardDescription>
                  Every check that runs before opening{" "}
                  {zone.valve_entity ?? "zone valve"}
                </CardDescription>
              </div>
              {gate_report.allowed ? (
                <Badge variant="success">
                  <ShieldCheck className="h-3.5 w-3.5" /> Clear to water
                </Badge>
              ) : (
                <Badge variant="destructive">
                  <ShieldAlert className="h-3.5 w-3.5" /> Held
                </Badge>
              )}
            </div>
          </CardHeader>
          <CardContent className="space-y-2">
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              {gate_report.checks.map((c) => (
                <div
                  key={c.key}
                  className="flex items-center gap-2 rounded-md border px-2.5 py-1.5 text-xs"
                >
                  {c.passed ? (
                    <CheckCircle2 className="h-3.5 w-3.5 text-emerald-500 shrink-0" />
                  ) : (
                    <XCircle className="h-3.5 w-3.5 text-red-500 shrink-0" />
                  )}
                  <span className="truncate font-medium">{c.key}</span>
                  {c.code && (
                    <Badge variant="destructive" className="ml-auto text-[10px]">
                      {c.code}
                    </Badge>
                  )}
                </div>
              ))}
            </div>

            {/* Quick Zone Switches */}
            <div className="mt-4 pt-4 border-t grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div className="flex items-center justify-between rounded-lg border p-2.5">
                <span className="text-xs font-medium">Zone Enabled</span>
                <Switch
                  checked={zone.enabled}
                  onCheckedChange={(v) => toggleControl({ enabled: v })}
                />
              </div>
              <div className="flex items-center justify-between rounded-lg border p-2.5">
                <span className="text-xs font-medium">Manual Hold</span>
                <Switch
                  checked={zone.manual_override}
                  onCheckedChange={(v) => toggleControl({ manual_override: v })}
                />
              </div>
              <div className="flex items-center justify-between rounded-lg border p-2.5">
                <span className="text-xs font-medium">
                  Mode: {zone.irrigation_mode}
                </span>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-6 px-2 text-xs"
                  onClick={() =>
                    toggleControl({
                      irrigation_mode:
                        zone.irrigation_mode === "steering"
                          ? "timer"
                          : "steering",
                    })
                  }
                >
                  Switch
                </Button>
              </div>
            </div>
          </CardContent>
        </Card>
      </div>

      {/* Probes + Zone Shots */}
      <div className="grid gap-4 lg:grid-cols-2">
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="text-base">Fused Probes</CardTitle>
          </CardHeader>
          <CardContent className="space-y-2">
            {zone.probes.map((p) => (
              <div
                key={p.entity_id}
                className="flex items-center justify-between rounded-lg border p-3 text-sm"
              >
                <div>
                  <p className="font-mono text-xs">{p.entity_id}</p>
                  <p className="text-xs text-muted-foreground uppercase">
                    {p.kind} · offset {p.offset >= 0 ? `+${p.offset}` : p.offset}
                  </p>
                </div>
                <div className="flex items-center gap-2 tabular-nums">
                  <strong>
                    {p.last_value !== null ? p.last_value.toFixed(2) : "—"}
                  </strong>
                  <Badge variant={p.healthy ? "success" : "destructive"}>
                    {p.healthy ? "Healthy" : "Excluded"}
                  </Badge>
                </div>
              </div>
            ))}
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="text-base">Recent Zone Shots</CardTitle>
          </CardHeader>
          <CardContent className="divide-y text-sm">
            {shots.slice(0, 8).map((s) => (
              <div
                key={s.id}
                className="flex items-center justify-between py-2 gap-2"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <Badge variant="outline">{s.phase}</Badge>
                    <span className="truncate text-xs">{s.reason}</span>
                  </div>
                </div>
                <div className="flex items-center gap-3 text-xs text-muted-foreground tabular-nums shrink-0">
                  <span>{s.duration_s}s</span>
                  <strong className="text-foreground">
                    {s.commanded_l.toFixed(2)} L
                  </strong>
                  <span>{fmtTime(s.at)}</span>
                </div>
              </div>
            ))}
          </CardContent>
        </Card>
      </div>

      {/* In-Situ Zone KPI Inspectors */}
      {paramDraft && (
        <>
          <MetricInspector
            open={kpiSheet === "vwc"}
            onOpenChange={(o) => !o && setKpiSheet(null)}
            title={`Moisture Steering Band · ${zone.name}`}
            subtitle={`Phase ${zone.live.phase} · Peak ${zone.live.peak_vwc > 0 ? zone.live.peak_vwc.toFixed(1) : "—"}% · Dryback ${zone.live.peak_vwc > 0 ? zone.live.dryback_pct.toFixed(1) : "—"}%`}
            liveValue={`${zone.live.vwc?.toFixed(1) ?? "—"}%`}
            tooltip="P1 ramps substrate up to P1 Target, P2 holds VWC above Re-water Threshold, and P0 waits for Dryback Target before starting morning shots."
            footer={
              <Button size="sm" disabled={savingParam} onClick={() => saveInlineParams("VWC targets")}>
                Save VWC Targets
              </Button>
            }
          >
            <RangeBandGraphic
              value={zone.live.vwc}
              domainMin={20}
              domainMax={85}
              bandMin={paramDraft.p2_threshold}
              bandMax={paramDraft.p1_target}
              target={paramDraft.p1_target}
              unit="%"
              lowLabel={`Re-water ${paramDraft.p2_threshold}%`}
              highLabel={`P1 Target ${paramDraft.p1_target}%`}
            />
            <InspectorTrendChart
              key={`vwc-${zone.id}`}
              title="Moisture (VWC) History"
              source={{ roomId, zoneId, field: "vwc" }}
              seriesSpec={{
                current: zone.live.vwc,
                amplitude: Math.max(4, paramDraft.dryback_target * 0.55),
                seedOffset: zone.id + 1.1,
                minClamp: 20,
                maxClamp: 85,
                decimals: 1,
                mode: "diurnal",
              }}
              unit="%"
              color="#3b82f6"
              bandMin={paramDraft.p2_threshold}
              bandMax={paramDraft.p1_target}
              target={paramDraft.p1_target}
              domain={[20, 85]}
            />
            <div className="grid grid-cols-2 gap-3 pt-1 border-t">
              <div className="space-y-1">
                <Label className="text-xs">P1 Target (%)</Label>
                <Input type="number" step={0.5} value={paramDraft.p1_target} onChange={(e) => setParamDraft({ ...paramDraft, p1_target: Number(e.target.value) })} />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">P2 Re-water (%)</Label>
                <Input type="number" step={0.5} value={paramDraft.p2_threshold} onChange={(e) => setParamDraft({ ...paramDraft, p2_threshold: Number(e.target.value) })} />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Dryback Target (%)</Label>
                <Input type="number" step={1} value={paramDraft.dryback_target} onChange={(e) => setParamDraft({ ...paramDraft, dryback_target: Number(e.target.value) })} />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Field Capacity (%)</Label>
                <Input type="number" step={0.5} value={paramDraft.field_capacity} onChange={(e) => setParamDraft({ ...paramDraft, field_capacity: Number(e.target.value) })} />
              </div>
            </div>
          </MetricInspector>

          <MetricInspector
            open={kpiSheet === "ec"}
            onOpenChange={(o) => !o && setKpiSheet(null)}
            title={`Pore EC Steering · ${zone.name}`}
            subtitle={`Settled EC ${zone.live.ec_settled?.toFixed(2) ?? "—"} mS · Feed ${room.env.feed_ec?.toFixed(2) ?? "—"} mS`}
            liveValue={`${zone.live.ec?.toFixed(2) ?? "—"} mS`}
            tooltip="When Pore EC exceeds P2 Target by >20%, top-up shots automatically scale up to gently dilute salts without over-saturating roots."
            footer={
              <Button size="sm" disabled={savingParam} onClick={() => saveInlineParams("Pore EC targets")}>
                Save EC Targets
              </Button>
            }
          >
            <RangeBandGraphic
              value={zone.live.ec}
              domainMin={0}
              domainMax={Math.max(10, paramDraft.max_ec + 1)}
              bandMin={Math.max(0.5, paramDraft.ec_target_p2 - 0.8)}
              bandMax={paramDraft.ec_target_p2 + 0.8}
              target={paramDraft.ec_target_p2}
              unit=" mS"
            />
            <InspectorTrendChart
              key={`ec-${zone.id}`}
              title="Pore EC History (mS/cm)"
              source={{ roomId, zoneId, field: "ec" }}
              seriesSpec={{
                current: zone.live.ec,
                amplitude: 0.75,
                seedOffset: zone.id + 4.2,
                minClamp: 0.5,
                maxClamp: Math.max(10, paramDraft.max_ec + 1),
                decimals: 2,
                mode: "diurnal",
              }}
              unit=" mS"
              color="#f59e0b"
              bandMin={Math.max(0.5, paramDraft.ec_target_p2 - 0.8)}
              bandMax={paramDraft.ec_target_p2 + 0.8}
              target={paramDraft.ec_target_p2}
              domain={[0, Math.max(10, paramDraft.max_ec + 1)]}
            />
            <div className="grid grid-cols-2 gap-3 pt-1 border-t">
              <div className="space-y-1">
                <Label className="text-xs">P2 EC Target (mS/cm)</Label>
                <Input type="number" step={0.2} value={paramDraft.ec_target_p2} onChange={(e) => setParamDraft({ ...paramDraft, ec_target_p2: Number(e.target.value) })} />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Max Safety EC (mS/cm)</Label>
                <Input type="number" step={0.2} value={paramDraft.max_ec} onChange={(e) => setParamDraft({ ...paramDraft, max_ec: Number(e.target.value) })} />
              </div>
            </div>
            <div className="flex items-center justify-between rounded-lg border p-2.5 text-xs">
              <span>EC Stacking PID Steering</span>
              <Switch checked={paramDraft.stacking_on} onCheckedChange={(v) => setParamDraft({ ...paramDraft, stacking_on: v })} />
            </div>
          </MetricInspector>

          <MetricInspector
            open={kpiSheet === "water"}
            onOpenChange={(o) => !o && setKpiSheet(null)}
            title={`Daily Water Budget · ${zone.name}`}
            subtitle={`${Math.round((zone.live.daily_vol_l * 1000) / Math.max(1, zone.plant_count))} mL/plant across ${zone.plant_count} plants`}
            liveValue={`${zone.live.daily_vol_l.toFixed(2)} L`}
            tooltip="Max Daily Volume caps routine shots to prevent overwatering; Min Daily Floor paces guaranteed moisture across lights-on."
            footer={
              <Button size="sm" disabled={savingParam} onClick={() => saveInlineParams("daily volume budget")}>
                Save Budget
              </Button>
            }
          >
            <RangeBandGraphic
              value={zone.live.daily_vol_l}
              domainMin={0}
              domainMax={Math.max(30, paramDraft.max_daily_volume * 1.2)}
              bandMin={paramDraft.min_daily_volume}
              bandMax={paramDraft.max_daily_volume}
              unit=" L"
              lowLabel={`Min Floor ${paramDraft.min_daily_volume} L`}
              highLabel={`Max Cap ${paramDraft.max_daily_volume} L`}
            />
            <div className="grid grid-cols-2 gap-3 pt-1 border-t">
              <div className="space-y-1">
                <Label className="text-xs">Min Daily Floor (L)</Label>
                <Input type="number" step={0.5} value={paramDraft.min_daily_volume} onChange={(e) => setParamDraft({ ...paramDraft, min_daily_volume: Number(e.target.value) })} />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Max Daily Cap (L)</Label>
                <Input type="number" step={1} value={paramDraft.max_daily_volume} onChange={(e) => setParamDraft({ ...paramDraft, max_daily_volume: Number(e.target.value) })} />
              </div>
            </div>
          </MetricInspector>

          <MetricInspector
            open={kpiSheet === "shot"}
            onOpenChange={(o) => !o && setKpiSheet(null)}
            title={`Routine Shot Sizing · ${zone.name}`}
            subtitle={`${zone.plant_count} plants × ${zone.substrate_l_per_plant} L = ${(zone.plant_count * zone.substrate_l_per_plant).toFixed(0)} L total substrate`}
            liveValue={`${zone.live.next_shot_l.toFixed(2)} L`}
            tooltip="Shot duration is calculated from substrate volume × shot % divided by total dripper flow (capped by room max_shot_duration_s)."
            footer={
              <>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    setKpiSheet(null);
                    setTestDialogOpen(true);
                  }}
                >
                  <Play className="h-3.5 w-3.5" /> Test Shot
                </Button>
                <Button size="sm" disabled={savingParam} onClick={() => saveInlineParams("shot size")}>
                  Save Shot Size
                </Button>
              </>
            }
          >
            <div className="grid grid-cols-3 gap-2 text-xs tabular-nums">
              <div className="rounded-lg border p-2.5">
                <span className="text-muted-foreground block">Per Plant</span>
                <strong>{Math.round((zone.live.next_shot_l * 1000) / Math.max(1, zone.plant_count))} mL</strong>
              </div>
              <div className="rounded-lg border p-2.5">
                <span className="text-muted-foreground block">Valve Time</span>
                <strong>{zone.live.next_shot_s}s</strong>
              </div>
              <div className="rounded-lg border p-2.5">
                <span className="text-muted-foreground block">Flow Rate</span>
                <strong>{(zone.plant_count * zone.drippers_per_plant * zone.dripper_flow_lph).toFixed(1)} L/h</strong>
              </div>
            </div>
            <div className="grid grid-cols-2 gap-3 pt-1 border-t">
              <div className="space-y-1">
                <Label className="text-xs">P2 Shot Size (% substrate)</Label>
                <Input type="number" step={0.2} value={paramDraft.p2_shot_size} onChange={(e) => setParamDraft({ ...paramDraft, p2_shot_size: Number(e.target.value) })} />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">P1 Initial Shot (%)</Label>
                <Input type="number" step={0.2} value={paramDraft.p1_initial} onChange={(e) => setParamDraft({ ...paramDraft, p1_initial: Number(e.target.value) })} />
              </div>
            </div>
          </MetricInspector>
        </>
      )}

      {/* Confirmed Test Shot Modal */}
      <Dialog
        open={testDialogOpen}
        onOpenChange={setTestDialogOpen}
        title={`Run Test Shot · ${zone.name}`}
        description="Opens pump, main line, and zone solenoid with readback verification. Always capped by room max shot duration."
        footer={
          <>
            <Button variant="outline" onClick={() => setTestDialogOpen(false)}>
              Cancel
            </Button>
            <Button onClick={confirmTestShot} disabled={firing}>
              <Droplets className="h-4 w-4" />
              {firing ? "Running..." : `Confirm ${testSeconds}s Test Shot`}
            </Button>
          </>
        }
      >
        <div className="space-y-3">
          <div className="space-y-1.5">
            <Label>Duration (seconds, 5 – {room.max_shot_duration_s}s)</Label>
            <Input
              type="number"
              min={5}
              max={room.max_shot_duration_s}
              value={testSeconds}
              onChange={(e) => setTestSeconds(Number(e.target.value))}
            />
          </div>
          <p className="text-xs text-muted-foreground tabular-nums">
            Estimated volume:{" "}
            <strong>
              {(
                (testSeconds *
                  zone.plant_count *
                  zone.drippers_per_plant *
                  zone.dripper_flow_lph) /
                3600
              ).toFixed(2)}{" "}
              L
            </strong>{" "}
            on valve <code className="font-mono">{zone.valve_entity}</code>.
          </p>
        </div>
      </Dialog>
    </div>
  );
}
