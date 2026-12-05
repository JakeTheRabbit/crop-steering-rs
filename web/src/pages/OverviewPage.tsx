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
import { Progress } from "@/components/ui/progress";
import { Sheet } from "@/components/ui/sheet";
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
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function OverviewPage({
  overview,
  selectedRoomId,
  onSelectZone,
  onRefresh,
  onNotify,
}: OverviewPageProps) {
  const [quickZone, setQuickZone] = React.useState<{
    roomId: string;
    zone: Zone;
    draft: ZoneParams;
  } | null>(null);
  const [savingQuick, setSavingQuick] = React.useState(false);
  const [advisorReport, setAdvisorReport] =
    React.useState<AiAdvisoryReport | null>(null);
  const [advisorLoading, setAdvisorLoading] = React.useState(false);

  const visibleBundles: RoomBundle[] =
    selectedRoomId === "all"
      ? overview.rooms
      : overview.rooms.filter((b) => b.room.id === selectedRoomId);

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
    await api.clearFault(roomId);
    onNotify("Cleared CS-301 hardware fault latch (watering remains OFF until re-enabled)");
    onRefresh();
  }

  return (
    <div className="space-y-6">
      {/* System Summary Strip (2x2 on mobile, 4-up on desktop) */}
      <div className="grid grid-cols-2 gap-2.5 sm:gap-4 lg:grid-cols-4">
        <Card>
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate">
                System Safety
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

        <Card>
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate">
                Rooms & Zones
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

        <Card>
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate">
                Water Today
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

        <Card>
          <CardContent className="p-3 sm:p-4 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <p className="text-[11px] sm:text-xs font-medium text-muted-foreground truncate">
                Open Alerts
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
                      <Badge
                        variant={room.env.lights_on ? "warning" : "secondary"}
                      >
                        {room.env.lights_on ? (
                          <Sun className="h-3 w-3" />
                        ) : (
                          <Moon className="h-3 w-3" />
                        )}
                        {room.env.lights_on ? "Lights On" : "Lights Off"}
                      </Badge>
                      {!room.watering_enabled && (
                        <Badge variant="destructive">Watering Off</Badge>
                      )}
                    </div>
                    <div className="flex items-center gap-2 max-w-xs">
                      <Progress value={dayPct} className="h-1.5" />
                      <span className="text-xs text-muted-foreground tabular-nums">
                        {dayPct}%
                      </span>
                    </div>
                  </div>

                  {/* Live Environment & Tank Pills + Read-Only Advisor Button */}
                  <div className="flex flex-wrap items-center gap-4 text-xs text-muted-foreground tabular-nums">
                    <span className="inline-flex items-center gap-1.5">
                      <Thermometer className="h-3.5 w-3.5" />
                      <strong className="text-foreground">
                        {room.env.air_temp_c?.toFixed(1) ?? "—"}°C
                      </strong>
                      · {room.env.humidity_pct?.toFixed(0) ?? "—"}% RH · VPD{" "}
                      <strong className="text-foreground">
                        {room.env.vpd_kpa?.toFixed(2) ?? "—"}
                      </strong>
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                      <Waves className="h-3.5 w-3.5 text-sky-500" />
                      Feed{" "}
                      <strong className="text-foreground">
                        {room.env.feed_ec?.toFixed(2) ?? "—"} mS
                      </strong>{" "}
                      / pH{" "}
                      <strong className="text-foreground">
                        {room.env.feed_ph?.toFixed(2) ?? "—"}
                      </strong>
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                      <Gauge className="h-3.5 w-3.5" />
                      Tank{" "}
                      <strong className="text-foreground">
                        {room.env.tank_level_pct?.toFixed(0) ?? "—"}%
                      </strong>{" "}
                      ({room.env.tank_litres?.toFixed(0) ?? "—"} L)
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                      <Droplets className="h-3.5 w-3.5 text-sky-500" />
                      Today{" "}
                      <strong className="text-foreground">
                        {roomWater.toFixed(1)} L
                      </strong>
                    </span>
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
                      <div className="grid grid-cols-2 gap-3">
                        <div className="rounded-lg bg-muted/60 p-3">
                          <span className="text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
                            VWC
                          </span>
                          <div className="mt-0.5 text-2xl font-semibold tracking-tight tabular-nums">
                            {zone.live.vwc !== null
                              ? `${zone.live.vwc.toFixed(1)}%`
                              : "—"}
                          </div>
                          <span className="text-[11px] text-muted-foreground tabular-nums">
                            Band {zone.params.p2_threshold}–{zone.params.p1_target}%
                          </span>
                        </div>

                        <div className="rounded-lg bg-muted/60 p-3">
                          <span className="text-[11px] font-medium uppercase tracking-wider text-muted-foreground flex items-center gap-1">
                            Pore EC
                            {ecHigh && (
                              <Flame className="h-3 w-3 text-amber-500" />
                            )}
                          </span>
                          <div className="mt-0.5 text-2xl font-semibold tracking-tight tabular-nums">
                            {zone.live.ec !== null
                              ? `${zone.live.ec.toFixed(1)}`
                              : "—"}
                            <span className="text-xs font-normal text-muted-foreground ml-1">
                              mS
                            </span>
                          </div>
                          <span className="text-[11px] text-muted-foreground tabular-nums">
                            Target {zone.params.ec_target_p2.toFixed(1)} mS
                          </span>
                        </div>
                      </div>

                      <div className="space-y-1.5 text-xs">
                        <div className="flex items-center justify-between text-muted-foreground tabular-nums">
                          <span>
                            Dryback{" "}
                            <strong className="text-foreground">
                              {zone.live.dryback_pct.toFixed(1)}%
                            </strong>
                          </span>
                          <span>
                            {zone.live.shot_count_today} shots ·{" "}
                            {fmtRelativeMin(zone.live.minutes_since_shot)}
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
    </div>
  );
}
