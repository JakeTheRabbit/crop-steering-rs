import * as React from "react";
import {
  Activity,
  AlertTriangle,
  Bot,
  Droplets,
  Flame,
  Gauge,
  Moon,
  ShieldAlert,
  SlidersHorizontal,
  Sparkles,
  Sun,
  Thermometer,
  Waves,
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
import {
  MetricInspector,
  TAPPABLE_CARD_CLS,
  TapHint,
} from "@/components/ui/metric-inspector";
import { Progress } from "@/components/ui/progress";
import { Sheet } from "@/components/ui/sheet";
import { RoomControlPanel } from "@/components/RoomControlPanel";
import {
  BandTrackVisual,
  DryCureVaultCard,
  MiniCurveVisual,
  SlabFillVisual,
  SteeringQuadrantMap,
  type OverviewVizMode,
} from "@/components/ZoneSteeringVisuals";
import { api } from "@/lib/api";
import type {
  AiAdvisoryReport,
  OverviewResponse,
  Phase,
  RoomBundle,
  Zone,
  ZoneParams,
} from "@/lib/types";
import { fmtRelativeMin, fmtTime } from "@/lib/utils";

function phaseBadgeVariant(phase: Phase) {
  switch (phase) {
    case "P0":
      return "secondary" as const;
    case "P1":
      return "info" as const;
    case "P2":
      return "success" as const;
    case "P3":
      return "outline" as const;
  }
}

interface OverviewPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onSelectZone: (roomId: string, zoneId: number) => void;
  onNavigate?: (page: "climate" | "dosing" | "alerts" | "recipes", roomId?: string) => void;
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function OverviewPage({
  overview,
  selectedRoomId,
  onSelectZone,
  onNavigate,
  onRefresh,
  onNotify,
}: OverviewPageProps) {
  const [kpiInspector, setKpiInspector] = React.useState<
    null | "safety" | "rooms" | "water" | "alerts"
  >(null);
  const [quickZone, setQuickZone] = React.useState<{
    roomId: string;
    zone: Zone;
    draft: ZoneParams;
  } | null>(null);
  const [savingQuick, setSavingQuick] = React.useState(false);
  const [advisorReport, setAdvisorReport] =
    React.useState<AiAdvisoryReport | null>(null);
  const [advisorLoading, setAdvisorLoading] = React.useState(false);
  const [vizMode, setVizMode] = React.useState<OverviewVizMode>(() => {
    const saved = localStorage.getItem("cs-overview-viz-mode");
    return saved === "curve" || saved === "map" ? saved : "slab";
  });

  function updateVizMode(next: OverviewVizMode) {
    setVizMode(next);
    try {
      localStorage.setItem("cs-overview-viz-mode", next);
    } catch {
      /* ignore */
    }
  }

  const visibleBundles: RoomBundle[] = (
    selectedRoomId === "all"
      ? overview.rooms
      : overview.rooms.filter((b) => b.room.id === selectedRoomId)
  )
    .slice()
    .sort((a, b) => {
      const aDry = a.room.room_type === "dry_cure" ? 1 : 0;
      const bDry = b.room.room_type === "dry_cure" ? 1 : 0;
      return aDry - bDry;
    });

  async function saveQuickEdit() {
    if (!quickZone) return;
    setSavingQuick(true);
    try {
      await api.patchZoneParams(
        quickZone.roomId,
        quickZone.zone.id,
        quickZone.draft,
      );
      onNotify(`Saved targets for ${quickZone.zone.name}`);
      setQuickZone(null);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to save targets");
    } finally {
      setSavingQuick(false);
    }
  }

  async function runAdvisor(roomId: string) {
    setAdvisorLoading(true);
    try {
      const res = await api.aiAdvise(roomId);
      setAdvisorReport(res.report);
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Advisor failed");
    } finally {
      setAdvisorLoading(false);
    }
  }

  async function clearFaultLatch(roomId: string) {
    try {
      await api.clearFault(roomId);
      onNotify("Cleared CS-301 hardware fault latch (watering remains OFF until re-enabled)");
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "The fault was not cleared");
    }
  }

  return (
    <div className="space-y-6">
      {/* System Summary Strip (2x2 on mobile, 4-up on desktop — every KPI card tappable!) */}
      <div className="grid grid-cols-2 gap-2.5 sm:gap-4 lg:grid-cols-4">
        <Card
          role="button"
          tabIndex={0}
          onClick={() => setKpiInspector("safety")}
          onKeyDown={(e) => e.key === "Enter" && setKpiInspector("safety")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate flex items-center gap-1">
                System Safety <TapHint />
              </p>
              <p className="mt-0.5 sm:mt-1 text-lg sm:text-xl font-semibold capitalize">
                {overview.safety.status}
              </p>
              <p className="text-[11px] sm:text-xs text-muted-foreground tabular-nums truncate">
                {overview.safety.safe_count} safe · {overview.safety.warning_count}{" "}
                warn
              </p>
            </div>
            <Badge
              className="hidden sm:inline-flex"
              variant={
                overview.safety.status === "safe"
                  ? "success"
                  : overview.safety.status === "warning"
                    ? "warning"
                    : "destructive"
              }
            >
              {overview.safety.status.toUpperCase()}
            </Badge>
          </CardContent>
        </Card>

        <Card
          role="button"
          tabIndex={0}
          onClick={() => setKpiInspector("rooms")}
          onKeyDown={(e) => e.key === "Enter" && setKpiInspector("rooms")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate flex items-center gap-1">
                Rooms & Zones <TapHint />
              </p>
              <p className="mt-0.5 sm:mt-1 text-lg sm:text-xl font-semibold tabular-nums">
                {overview.rooms.length} ·{" "}
                {overview.rooms.reduce((a, b) => a + b.zones.length, 0)} zones
              </p>
              <p className="text-[11px] sm:text-xs text-muted-foreground truncate">
                {overview.rooms.filter((r) => r.room.watering_enabled).length}{" "}
                active
              </p>
            </div>
            <Activity className="h-4 w-4 sm:h-5 sm:w-5 shrink-0 text-muted-foreground" />
          </CardContent>
        </Card>

        <Card
          role="button"
          tabIndex={0}
          onClick={() => setKpiInspector("water")}
          onKeyDown={(e) => e.key === "Enter" && setKpiInspector("water")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate flex items-center gap-1">
                Water Today <TapHint />
              </p>
              <p className="mt-0.5 sm:mt-1 text-lg sm:text-xl font-semibold tabular-nums">
                {overview.rooms
                  .flatMap((r) => r.zones)
                  .reduce((sum, z) => sum + z.live.daily_vol_l, 0)
                  .toFixed(1)}{" "}
                L
              </p>
              <p className="text-[11px] sm:text-xs text-muted-foreground tabular-nums truncate">
                {overview.rooms
                  .flatMap((r) => r.zones)
                  .reduce((sum, z) => sum + z.live.shot_count_today, 0)}{" "}
                shots
              </p>
            </div>
            <Droplets className="h-4 w-4 sm:h-5 sm:w-5 shrink-0 text-sky-500" />
          </CardContent>
        </Card>

        <Card
          role="button"
          tabIndex={0}
          onClick={() => setKpiInspector("alerts")}
          onKeyDown={(e) => e.key === "Enter" && setKpiInspector("alerts")}
          className={`group ${TAPPABLE_CARD_CLS}`}
        >
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate flex items-center gap-1">
                Open Alerts <TapHint />
              </p>
              <p className="mt-0.5 sm:mt-1 text-lg sm:text-xl font-semibold tabular-nums">
                {overview.active_alerts.length}
              </p>
              <p className="text-[11px] sm:text-xs text-muted-foreground truncate">
                {overview.active_alerts[0]?.code
                  ? `${overview.active_alerts[0].code} · ${overview.active_alerts[0].title}`
                  : "All clear"}
              </p>
            </div>
            <AlertTriangle
              className={
                overview.active_alerts.length > 0
                  ? "h-4 w-4 sm:h-5 sm:w-5 shrink-0 text-amber-500"
                  : "h-4 w-4 sm:h-5 sm:w-5 shrink-0 text-muted-foreground"
              }
            />
          </CardContent>
        </Card>
      </div>

      {/* Rooms & Zone Cards */}
      {visibleBundles.map(({ room, zones }) => {
        if (room.room_type === "dry_cure") {
          return (
            <section key={room.id} className="space-y-4">
              <DryCureVaultCard
                room={room}
                onOpenClimate={() => onNavigate?.("climate", room.id)}
              />
              {!overview.demo_mode && (
                <RoomControlPanel
                  room={room}
                  zones={zones}
                  serverShadow={overview.shadow ?? false}
                  onRefresh={onRefresh}
                  onNotify={onNotify}
                />
              )}
            </section>
          );
        }

        const dayPct = Math.min(
          100,
          Math.round((room.grow_day / Math.max(1, room.grow_total_days)) * 100),
        );
        const roomWater = zones.reduce((s, z) => s + z.live.daily_vol_l, 0);

        return (
          <section key={room.id} className="space-y-4">
            {/* Hardware Fault Banner if Latched */}
            {room.hardware_fault_latch && (
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-destructive/50 bg-destructive/10 p-4 text-sm">
                <div className="flex items-start gap-2.5">
                  <ShieldAlert className="h-5 w-5 text-destructive shrink-0 mt-0.5" />
                  <div>
                    <p className="font-semibold text-destructive">
                      CS-301 Hardware Fault Latch Active · {room.name}
                    </p>
                    <p className="text-xs text-muted-foreground mt-0.5">
                      {room.hardware_fault_latch}. Physically verify all valves
                      and pumps are OFF before clearing.
                    </p>
                  </div>
                </div>
                <Button
                  variant="destructive"
                  size="sm"
                  onClick={() => clearFaultLatch(room.id)}
                >
                  Verify & Clear Latch
                </Button>
              </div>
            )}

            {/* Room Hero Header */}
            <Card>
              <CardContent className="p-5 space-y-4">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <h2 className="text-lg font-semibold tracking-tight">
                        {room.name}
                      </h2>
                      <Badge variant="outline" className="capitalize">
                        {room.substrate}
                      </Badge>
                      <Badge variant="secondary">
                        {room.grow_stage} · Day {room.grow_day}/
                        {room.grow_total_days}
                      </Badge>
                      {(overview.demo_mode || room.runtime?.last_pass_at) && (
                        <Badge variant={room.env.lights_on ? "warning" : "secondary"}>
                          {room.env.lights_on ? (
                            <Sun className="h-3 w-3" />
                          ) : (
                            <Moon className="h-3 w-3" />
                          )}
                          {room.env.lights_on ? "Lights On" : "Lights Off"}
                        </Badge>
                      )}
                      {!room.watering_enabled && (
                        <Badge variant="destructive">Watering Off</Badge>
                      )}
                      {room.manifold_state?.leak_detected && (
                        <Badge variant="destructive">Sump Leak</Badge>
                      )}
                      {room.env.co2_tank_empty_warn && (
                        <Badge variant="warning">CO₂ Tank Low</Badge>
                      )}
                      {room.env.low_co2_dimmed && (
                        <Badge variant="warning">Low-CO₂ Dim</Badge>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center gap-3">
                      <div className="flex items-center gap-2 w-40 sm:w-52">
                        <Progress value={dayPct} className="h-1.5" />
                        <span className="text-xs text-muted-foreground tabular-nums">
                          {dayPct}%
                        </span>
                      </div>
                      {/* 3-Mode VWC & Pore EC Visual Switcher */}
                      <div
                        role="group"
                        aria-label="Zone visual display mode"
                        className="inline-flex items-center rounded-md border bg-muted/40 p-0.5 text-[11px]"
                      >
                        {(
                          [
                            ["slab", "Slab Fill"],
                            ["curve", overview.demo_mode ? "24h Curve" : "Recent Curve"],
                            ["map", "Steering Map"],
                          ] as const
                        ).map(([id, label]) => (
                          <button
                            key={id}
                            type="button"
                            onClick={() => updateVizMode(id)}
                            className={`rounded px-2 py-0.5 font-medium transition-colors cursor-pointer ${
                              vizMode === id
                                ? "bg-background text-foreground shadow-xs"
                                : "text-muted-foreground hover:text-foreground"
                            }`}
                          >
                            {label}
                          </button>
                        ))}
                      </div>
                    </div>
                  </div>

                  {/* Tappable Live Environment & Tank Pills + Read-Only Advisor Button */}
                  <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground tabular-nums">
                    <button
                      type="button"
                      onClick={() => onNavigate?.("climate", room.id)}
                      className="inline-flex items-center gap-1.5 rounded-md border px-2 py-1 hover:border-primary/50 hover:bg-accent/50 transition-colors cursor-pointer"
                      title="Open Climate & Environmental Control"
                    >
                      <Thermometer className="h-3.5 w-3.5 text-red-400" />
                      <strong className="text-foreground">
                        {room.env.air_temp_c?.toFixed(1) ?? "—"}°C
                      </strong>
                      · {room.env.humidity_pct?.toFixed(0) ?? "—"}% · VPD{" "}
                      <strong className="text-foreground">
                        {room.env.vpd_kpa?.toFixed(2) ?? "—"}
                      </strong>
                    </button>
                    <button
                      type="button"
                      onClick={() => onNavigate?.("dosing", room.id)}
                      className="inline-flex items-center gap-1.5 rounded-md border px-2 py-1 hover:border-primary/50 hover:bg-accent/50 transition-colors cursor-pointer"
                      title="Open Dosing & Feed Tank"
                    >
                      <Waves className="h-3.5 w-3.5 text-sky-500" />
                      Feed{" "}
                      <strong className="text-foreground">
                        {room.env.feed_ec?.toFixed(2) ?? "—"} mS
                      </strong>{" "}
                      / pH{" "}
                      <strong className="text-foreground">
                        {room.env.feed_ph?.toFixed(2) ?? "—"}
                      </strong>
                    </button>
                    <button
                      type="button"
                      onClick={() => onNavigate?.("dosing", room.id)}
                      className="inline-flex items-center gap-1.5 rounded-md border px-2 py-1 hover:border-primary/50 hover:bg-accent/50 transition-colors cursor-pointer"
                      title="Inspect Reservoir Level & Cutoff"
                    >
                      <Gauge className="h-3.5 w-3.5" />
                      Tank{" "}
                      <strong className="text-foreground">
                        {room.env.tank_level_pct?.toFixed(0) ?? "—"}%
                      </strong>{" "}
                      ({room.env.tank_litres?.toFixed(0) ?? "—"} L)
                    </button>
                    <button
                      type="button"
                      onClick={() => setKpiInspector("water")}
                      className="inline-flex items-center gap-1.5 rounded-md border px-2 py-1 hover:border-primary/50 hover:bg-accent/50 transition-colors cursor-pointer"
                      title="View Water Distribution Breakdown"
                    >
                      <Droplets className="h-3.5 w-3.5 text-sky-500" />
                      Today{" "}
                      <strong className="text-foreground">
                        {roomWater.toFixed(1)} L
                      </strong>
                    </button>
                    <Button
                      variant="outline"
                      size="sm"
                      className="h-7 text-xs"
                      disabled={advisorLoading}
                      onClick={() => runAdvisor(room.id)}
                    >
                      <Bot className="h-3.5 w-3.5" />
                      {advisorLoading ? "Analyzing..." : "Room Advisor"}
                    </Button>
                  </div>
                </div>
              </CardContent>
            </Card>

            {!overview.demo_mode && (
              <RoomControlPanel
                room={room}
                zones={zones}
                serverShadow={overview.shadow ?? false}
                onRefresh={onRefresh}
                onNotify={onNotify}
              />
            )}

            {/* Room-level 2D Steering Map when 'map' mode is active */}
            {vizMode === "map" && zones.length > 0 && (
              <SteeringQuadrantMap
                roomName={room.name}
                zones={zones}
                onSelectZone={(zid) => onSelectZone(room.id, zid)}
              />
            )}

            {/* Zone Cards Grid */}
            <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
              {zones.map((zone) => {
                const budgetPct = Math.min(
                  100,
                  (zone.live.daily_vol_l /
                    Math.max(1, zone.params.max_daily_volume)) *
                    100,
                );
                const ecHigh =
                  zone.live.ec !== null &&
                  zone.live.ec > zone.params.ec_target_p2 * 1.15;

                return (
                  <Card
                    key={zone.id}
                    className="group transition-all hover:border-foreground/30 hover:shadow-sm flex flex-col justify-between"
                  >
                    <CardHeader className="pb-3">
                      <div className="flex items-start justify-between gap-2">
                        <button
                          type="button"
                          onClick={() => onSelectZone(room.id, zone.id)}
                          className="text-left cursor-pointer"
                        >
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge variant={phaseBadgeVariant(zone.live.phase)}>
                              {zone.live.phase}
                            </Badge>
                            {zone.irrigation_mode === "timer" && (
                              <Badge variant="outline">Timer</Badge>
                            )}
                            {!zone.enabled && (
                              <Badge variant="destructive">Paused</Badge>
                            )}
                            {zone.live.backed_up && (
                              <Badge variant="destructive">Drain CS-310</Badge>
                            )}
                            {ecHigh && (
                              <Badge variant="warning">
                                <Flame className="h-3 w-3" /> High EC
                              </Badge>
                            )}
                            {zone.live.last_suggestion?.changed && (
                              <Badge
                                variant="info"
                                title={zone.live.last_suggestion.rationale}
                              >
                                <Sparkles className="h-3 w-3" /> Vmax
                              </Badge>
                            )}
                          </div>
                          <CardTitle className="mt-2 text-base group-hover:underline">
                            {zone.name}
                          </CardTitle>
                        </button>
                        <Button
                          variant="ghost"
                          size="icon"
                          className="h-8 w-8 shrink-0"
                          title="Quick Edit Targets"
                          onClick={() =>
                            setQuickZone({
                              roomId: room.id,
                              zone,
                              draft: { ...zone.params },
                            })
                          }
                        >
                          <SlidersHorizontal className="h-4 w-4" />
                        </Button>
                      </div>
                    </CardHeader>

                    <CardContent className="space-y-4">
                      {vizMode === "slab" ? (
                        <SlabFillVisual zone={zone} />
                      ) : vizMode === "curve" ? (
                        <MiniCurveVisual zone={zone} />
                      ) : (
                        <BandTrackVisual zone={zone} />
                      )}

                      <div className="space-y-1.5 text-xs">
                        <div className="flex items-center justify-between text-muted-foreground tabular-nums">
                          <span>
                            Dryback{" "}
                            <strong className="text-foreground">
                              {zone.live.peak_vwc > 0 ? `${zone.live.dryback_pct.toFixed(1)}%` : "—"}
                            </strong>
                          </span>
                          <span>
                            {zone.live.shot_count_today} shots ·{" "}
                            {zone.live.last_shot_at && !zone.live.last_shot_is_anchor ? fmtRelativeMin(zone.live.minutes_since_shot) : "none yet"}
                          </span>
                        </div>
                        <div className="flex items-center justify-between text-muted-foreground tabular-nums">
                          <span>Daily budget</span>
                          <span>
                            {zone.live.daily_vol_l.toFixed(1)} /{" "}
                            {zone.params.max_daily_volume.toFixed(0)} L
                          </span>
                        </div>
                        <Progress
                          value={budgetPct}
                          className="h-1.5"
                          indicatorClassName={
                            budgetPct >= 85 ? "bg-amber-500" : "bg-sky-600"
                          }
                        />
                      </div>

                      <div className="flex items-center justify-between pt-1 border-t text-xs">
                        <span className="truncate text-muted-foreground pr-2">
                          {zone.live.blocked_by ?? zone.live.status_label}
                        </span>
                        <Button
                          variant="link"
                          size="sm"
                          className="h-auto p-0 text-xs shrink-0"
                          onClick={() => onSelectZone(room.id, zone.id)}
                        >
                          Details →
                        </Button>
                      </div>
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          </section>
        );
      })}

      {/* Recent Shots Strip */}
      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-sm font-medium">
            Recent Watering Shots
          </CardTitle>
          <CardDescription>
            Latest verified pump/valve shots across all rooms
          </CardDescription>
        </CardHeader>
        <CardContent>
          <div className="divide-y text-sm">
            {overview.recent_shots.slice(0, 6).map((shot) => (
              <div
                key={shot.id}
                className="flex flex-wrap items-center justify-between gap-2 py-2.5"
              >
                <div className="flex items-center gap-2.5">
                  <Badge variant={phaseBadgeVariant(shot.phase)}>
                    {shot.phase}
                  </Badge>
                  <span className="font-medium">{shot.zone_name}</span>
                  <span className="text-xs text-muted-foreground">
                    {shot.reason}
                  </span>
                </div>
                <div className="flex items-center gap-4 text-xs text-muted-foreground tabular-nums">
                  <span>{shot.duration_s}s</span>
                  <strong className="text-foreground">
                    {shot.commanded_l.toFixed(2)} L
                  </strong>
                  <span>{fmtTime(shot.at)}</span>
                </div>
              </div>
            ))}
          </div>
        </CardContent>
      </Card>

      {/* Read-Only AI / Deterministic Advisor Dialog */}
      <Dialog
        open={advisorReport !== null}
        onOpenChange={(o) => !o && setAdvisorReport(null)}
        title="Steering Advisor Report (Read-Only)"
        description={
          advisorReport
            ? `Source: ${advisorReport.source} · Budget: ${advisorReport.calls_used_today}/${advisorReport.daily_budget} calls today. Never operates hardware.`
            : undefined
        }
        footer={
          <Button onClick={() => setAdvisorReport(null)}>Close</Button>
        }
      >
        {advisorReport && (
          <div className="space-y-4 text-sm">
            <div className="rounded-lg bg-muted/60 p-3 whitespace-pre-wrap text-xs leading-relaxed">
              {advisorReport.summary}
            </div>
            <div className="space-y-1.5">
              <p className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
                Observations
              </p>
              <ul className="list-disc pl-4 space-y-1 text-xs">
                {advisorReport.observations.map((o, i) => (
                  <li key={i}>{o}</li>
                ))}
              </ul>
            </div>
            <div className="space-y-1.5">
              <p className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
                Bounded Recommendations
              </p>
              <ul className="list-disc pl-4 space-y-1 text-xs">
                {advisorReport.recommendations.map((r, i) => (
                  <li key={i}>{r}</li>
                ))}
              </ul>
            </div>
          </div>
        )}
      </Dialog>

      {/* Quick Edit Slide-Over Sheet */}
      <Sheet
        open={quickZone !== null}
        onOpenChange={(open) => !open && setQuickZone(null)}
        title={quickZone ? `Quick Edit · ${quickZone.zone.name}` : "Quick Edit"}
        description="Adjust common steering targets. Changes are validated fail-closed and logged in History."
      >
        {quickZone && (
          <div className="space-y-4">
            {quickZone.zone.live.last_suggestion?.changed && (
              <div className="rounded-lg border border-sky-500/30 bg-sky-500/10 p-3 space-y-2 text-xs">
                <p className="font-medium text-sky-700 dark:text-sky-300 flex items-center gap-1.5">
                  <Sparkles className="h-3.5 w-3.5" /> Auto-Setpoint Suggestion
                </p>
                <p className="text-muted-foreground">
                  {quickZone.zone.live.last_suggestion.rationale}
                </p>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-7 text-xs"
                  onClick={() => {
                    const sug = quickZone.zone.live.last_suggestion!;
                    setQuickZone({
                      ...quickZone,
                      draft: {
                        ...quickZone.draft,
                        field_capacity: sug.field_capacity,
                        p1_target: sug.p1_target,
                        p2_threshold: sug.p2_threshold,
                      },
                    });
                  }}
                >
                  Load Suggestion into Draft
                </Button>
              </div>
            )}

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>P1 Target VWC (%)</Label>
                <Input
                  type="number"
                  step="0.5"
                  value={quickZone.draft.p1_target}
                  onChange={(e) =>
                    setQuickZone({
                      ...quickZone,
                      draft: {
                        ...quickZone.draft,
                        p1_target: Number(e.target.value),
                      },
                    })
                  }
                />
              </div>
              <div className="space-y-1.5">
                <Label>P2 Re-water VWC (%)</Label>
                <Input
                  type="number"
                  step="0.5"
                  value={quickZone.draft.p2_threshold}
                  onChange={(e) =>
                    setQuickZone({
                      ...quickZone,
                      draft: {
                        ...quickZone.draft,
                        p2_threshold: Number(e.target.value),
                      },
                    })
                  }
                />
              </div>
              <div className="space-y-1.5">
                <Label>P2 Shot Size (%)</Label>
                <Input
                  type="number"
                  step="0.5"
                  value={quickZone.draft.p2_shot_size}
                  onChange={(e) =>
                    setQuickZone({
                      ...quickZone,
                      draft: {
                        ...quickZone.draft,
                        p2_shot_size: Number(e.target.value),
                      },
                    })
                  }
                />
              </div>
              <div className="space-y-1.5">
                <Label>P2 EC Target (mS/cm)</Label>
                <Input
                  type="number"
                  step="0.1"
                  value={quickZone.draft.ec_target_p2}
                  onChange={(e) =>
                    setQuickZone({
                      ...quickZone,
                      draft: {
                        ...quickZone.draft,
                        ec_target_p2: Number(e.target.value),
                      },
                    })
                  }
                />
              </div>
              <div className="space-y-1.5">
                <Label>Overnight Dryback (%)</Label>
                <Input
                  type="number"
                  step="1"
                  value={quickZone.draft.dryback_target}
                  onChange={(e) =>
                    setQuickZone({
                      ...quickZone,
                      draft: {
                        ...quickZone.draft,
                        dryback_target: Number(e.target.value),
                      },
                    })
                  }
                />
              </div>
              <div className="space-y-1.5">
                <Label>Max Daily Budget (L)</Label>
                <Input
                  type="number"
                  step="1"
                  value={quickZone.draft.max_daily_volume}
                  onChange={(e) =>
                    setQuickZone({
                      ...quickZone,
                      draft: {
                        ...quickZone.draft,
                        max_daily_volume: Number(e.target.value),
                      },
                    })
                  }
                />
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-4 border-t">
              <Button variant="outline" onClick={() => setQuickZone(null)}>
                Cancel
              </Button>
              <Button onClick={saveQuickEdit} disabled={savingQuick}>
                {savingQuick ? "Applying..." : "Apply Targets"}
              </Button>
            </div>
          </div>
        )}
      </Sheet>

      {/* In-Situ Facility KPI Inspectors (Safety, Rooms, Water Today, Open Alerts) */}
      <MetricInspector
        open={kpiInspector === "safety"}
        onOpenChange={(o) => !o && setKpiInspector(null)}
        title="System Safety Breakdown"
        subtitle="Tap any zone to jump straight to its 24h curve and 11-check guard chain"
        liveValue={overview.safety.status.toUpperCase()}
        badge={{
          label: `${overview.safety.safe_count} safe · ${overview.safety.warning_count} warn`,
          variant: overview.safety.status === "safe" ? "success" : "warning",
        }}
      >
        <div className="space-y-2">
          {overview.rooms.flatMap((b) =>
            b.zones.map((z) => (
              <button
                key={`${b.room.id}-${z.id}`}
                type="button"
                onClick={() => {
                  setKpiInspector(null);
                  onSelectZone(b.room.id, z.id);
                }}
                className="flex w-full items-center justify-between rounded-lg border p-3 text-left text-xs hover:bg-accent/50 transition-colors cursor-pointer"
              >
                <div>
                  <p className="font-semibold text-sm">{z.name}</p>
                  <p className="text-muted-foreground tabular-nums">
                    {b.room.name} · {z.live.phase} · VWC {z.live.vwc?.toFixed(1) ?? "—"}% · EC {z.live.ec?.toFixed(2) ?? "—"} mS
                  </p>
                </div>
                <Badge
                  variant={
                    z.live.safety === "safe"
                      ? "success"
                      : z.live.safety.startsWith("approaching")
                        ? "warning"
                        : "destructive"
                  }
                >
                  {z.live.safety.replace(/_/g, " ")}
                </Badge>
              </button>
            )),
          )}
        </div>
      </MetricInspector>

      <MetricInspector
        open={kpiInspector === "rooms"}
        onOpenChange={(o) => !o && setKpiInspector(null)}
        title="Rooms & Quick Navigation"
        subtitle="Jump straight into Climate, Recipes, or Dosing for any room"
        liveValue={`${overview.rooms.length} Rooms`}
      >
        <div className="space-y-2.5">
          {overview.rooms.map((b) => (
            <div key={b.room.id} className="rounded-lg border p-3 space-y-2.5 text-xs">
              <div className="flex items-center justify-between">
                <div>
                  <p className="font-semibold text-sm">{b.room.name}</p>
                  <p className="text-muted-foreground">
                    {b.room.grow_stage} · Day {b.room.grow_day}/{b.room.grow_total_days} · {b.zones.length} zones
                  </p>
                </div>
                <Badge variant={b.room.watering_enabled ? "success" : "destructive"}>
                  {b.room.watering_enabled ? "Watering ON" : "Paused"}
                </Badge>
              </div>
              <div className="flex flex-wrap gap-1.5">
                <Button
                  size="sm"
                  variant="outline"
                  className="h-7 text-xs"
                  onClick={() => {
                    setKpiInspector(null);
                    onNavigate?.("climate", b.room.id);
                  }}
                >
                  Climate & Env
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-7 text-xs"
                  onClick={() => {
                    setKpiInspector(null);
                    onNavigate?.("recipes", b.room.id);
                  }}
                >
                  Strain Recipes
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-7 text-xs"
                  onClick={() => {
                    setKpiInspector(null);
                    onNavigate?.("dosing", b.room.id);
                  }}
                >
                  Tank & Dosing
                </Button>
              </div>
            </div>
          ))}
        </div>
      </MetricInspector>

      <MetricInspector
        open={kpiInspector === "water"}
        onOpenChange={(o) => !o && setKpiInspector(null)}
        title="Water Delivered Today"
        subtitle="Per-zone daily delivery vs max budget (tap a zone to inspect)"
        liveValue={`${overview.rooms
          .flatMap((r) => r.zones)
          .reduce((sum, z) => sum + z.live.daily_vol_l, 0)
          .toFixed(1)} L`}
      >
        <div className="space-y-3 tabular-nums">
          {overview.rooms.flatMap((b) =>
            b.zones.map((z) => {
              const pct = Math.min(
                100,
                Math.round((z.live.daily_vol_l / Math.max(1, z.params.max_daily_volume)) * 100),
              );
              const mlPlant = Math.round(
                (z.live.daily_vol_l * 1000) / Math.max(1, z.plant_count),
              );
              return (
                <button
                  key={`${b.room.id}-${z.id}`}
                  type="button"
                  onClick={() => {
                    setKpiInspector(null);
                    onSelectZone(b.room.id, z.id);
                  }}
                  className="w-full text-left space-y-1.5 rounded-lg border p-3 hover:bg-accent/40 transition-colors cursor-pointer"
                >
                  <div className="flex items-center justify-between text-xs">
                    <span className="font-semibold">{z.name}</span>
                    <span>
                      <strong>{z.live.daily_vol_l.toFixed(1)} L</strong> / {z.params.max_daily_volume} L · {mlPlant} mL/plant
                    </span>
                  </div>
                  <Progress value={pct} />
                  <p className="text-[11px] text-muted-foreground">
                    {b.room.name} · {z.live.shot_count_today} shots today ({pct}% of cap)
                  </p>
                </button>
              );
            }),
          )}
        </div>
      </MetricInspector>

      <MetricInspector
        open={kpiInspector === "alerts"}
        onOpenChange={(o) => !o && setKpiInspector(null)}
        title="Active Alerts Quick Triage"
        subtitle="Dismiss resolved alerts in-situ or open the full CS-xxx catalog"
        liveValue={String(overview.active_alerts.length)}
        footer={
          <Button
            size="sm"
            variant="outline"
            onClick={() => {
              setKpiInspector(null);
              onNavigate?.("alerts");
            }}
          >
            Open Alerts & Rules
          </Button>
        }
      >
        {overview.active_alerts.length === 0 ? (
          <p className="py-6 text-center text-sm text-muted-foreground">
            All systems clear — zero active alerts.
          </p>
        ) : (
          <div className="space-y-2.5">
            {overview.active_alerts.map((a) => (
              <div key={a.id} className="rounded-lg border p-3 space-y-1.5 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Badge variant={a.severity === "critical" ? "destructive" : "warning"}>
                      {a.code}
                    </Badge>
                    <span className="font-semibold">{a.title}</span>
                  </div>
                  <Button
                    size="sm"
                    variant="ghost"
                    className="h-7 text-xs"
                    onClick={async () => {
                      await api.dismissAlert(a.id);
                      onNotify(`Dismissed ${a.code}`);
                      onRefresh();
                    }}
                  >
                    Dismiss
                  </Button>
                </div>
                <p className="text-muted-foreground">{a.message}</p>
              </div>
            ))}
          </div>
        )}
      </MetricInspector>
    </div>
  );
}
