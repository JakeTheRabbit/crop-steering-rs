import * as React from "react";
import { Beaker, Droplet, FlaskConical, Gauge, Save, Wrench } from "lucide-react";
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
import { api } from "@/lib/api";
import type { DosingPump, OverviewResponse, TwoPointCalibration } from "@/lib/types";
import { fmtDateTime } from "@/lib/utils";

interface DosingPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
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
  const [running, setRunning] = React.useState(false);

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

  // Pump Catch-Test State
  const [calPumpId, setCalPumpId] = React.useState("");
  const [catchMl, setCatchMl] = React.useState(150);
  const [catchSec, setCatchSec] = React.useState(60);

  React.useEffect(() => {
    if (bundle?.dosing_pumps[0] && !calPumpId) {
      setCalPumpId(bundle.dosing_pumps[0].id);
    }
  }, [bundle?.room.id]);

  if (!bundle) return null;
  const { room, dosing_pumps, zones } = bundle;
  const dailyRoomL = Math.max(
    1,
    zones.reduce((sum, z) => sum + z.live.daily_vol_l, 0),
  );
  const usableTankL = Math.max(
    0,
    (room.env.tank_litres ?? 0) - (room.tank_min_pct / 100) * room.env.tank_capacity_l,
  );
  const daysUntilCutoff = Number((usableTankL / dailyRoomL).toFixed(1));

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
      await api.runDose(room.id, dosePump.id, doseMl);
      onNotify(`Dosed ${doseMl} mL via ${dosePump.name}`);
      setDosePump(null);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Dose failed");
    } finally {
      setRunning(false);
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

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">
            Dosing, Tank & Calibration · {room.name}
          </h1>
          <p className="text-sm text-muted-foreground">
            Feed water safety bands, stock tanks, and 2-point pH/EC + pump flow calibration.
          </p>
        </div>
        <TabsList
          value={tab}
          onChange={setTab}
          items={[
            { value: "tank", label: "Tank & Pumps" },
            { value: "cal", label: "Calibration" },
          ]}
        />
      </div>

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
                  <span className="text-foreground/80">~{daysUntilCutoff}d left</span>
                </div>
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

          <div className="grid gap-4 md:grid-cols-2">
            {dosing_pumps.length === 0 ? (
              <Card className="md:col-span-2">
                <CardContent className="p-8 text-center text-sm text-muted-foreground">
                  No dosing pumps configured for {room.name}. Switch to Flower Room 1 to inspect dosing pumps.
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
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={(e) => {
                          e.stopPropagation();
                          setDosePump(pump);
                          setDoseMl(Math.round(pump.target_ml_per_100l));
                        }}
                      >
                        <Droplet className="h-3.5 w-3.5" /> Run Manual Dose
                      </Button>
                    </CardContent>
                  </Card>
                );
              })
            )}
          </div>
        </>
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

      {/* In-Situ Metric Inspectors (Tank, Feed EC, Feed pH, Stock Pump) */}
      <MetricInspector
        open={inspector?.kind === "tank"}
        onOpenChange={(o) => !o && setInspector(null)}
        title={`Feed Reservoir · ${room.name}`}
        subtitle={`Capacity ${room.env.tank_capacity_l} L · Room draw ~${dailyRoomL.toFixed(1)} L/day`}
        liveValue={`${room.env.tank_level_pct?.toFixed(0) ?? "—"}%`}
        badge={{
          label: `~${daysUntilCutoff} days to cutoff`,
          variant: daysUntilCutoff < 1.5 ? "warning" : "success",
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
          title="Reservoir Level History (%)"
          seriesSpec={{
            current: room.env.tank_level_pct ?? 76,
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
            <strong className="text-sm">{usableTankL.toFixed(0)} L</strong>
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
        subtitle={`Est. TDS ${Math.round((room.env.feed_ec ?? 0) * 500)} ppm (500) · ${Math.round((room.env.feed_ec ?? 0) * 700)} ppm (700)`}
        liveValue={`${room.env.feed_ec?.toFixed(2) ?? "—"} mS`}
        badge={{
          label:
            (room.env.feed_ec ?? 0) >= room.feed_ec_min &&
            (room.env.feed_ec ?? 0) <= room.feed_ec_max
              ? "In Band"
              : "Out of Band (CS-808)",
          variant:
            (room.env.feed_ec ?? 0) >= room.feed_ec_min &&
            (room.env.feed_ec ?? 0) <= room.feed_ec_max
              ? "success"
              : "destructive",
        }}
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
          title="Feed EC History (mS/cm)"
          seriesSpec={{
            current: room.env.feed_ec ?? 2.65,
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
        badge={{
          label:
            (room.env.feed_ph ?? 0) >= room.feed_ph_min &&
            (room.env.feed_ph ?? 0) <= room.feed_ph_max
              ? "In Band"
              : "Out of Band (CS-808)",
          variant:
            (room.env.feed_ph ?? 0) >= room.feed_ph_min &&
            (room.env.feed_ph ?? 0) <= room.feed_ph_max
              ? "success"
              : "destructive",
        }}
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
          title="Feed pH History"
          seriesSpec={{
            current: room.env.feed_ph ?? 5.88,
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
                      (p.target_ml_per_100l * (room.env.tank_litres ?? 100)) / 100,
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

      {/* Confirmed Dose Dialog */}
      <Dialog
        open={dosePump !== null}
        onOpenChange={(o) => !o && setDosePump(null)}
        title={dosePump ? `Confirm Dose · ${dosePump.name}` : "Confirm Dose"}
        description="Irrigation is automatically held during dosing. Volume is bounded to 1–5000 mL and 600s max runtime (CS-801)."
        footer={
          <>
            <Button variant="outline" onClick={() => setDosePump(null)}>
              Cancel
            </Button>
            <Button onClick={confirmDose} disabled={running}>
              {running ? "Dosing..." : `Dose ${doseMl} mL`}
            </Button>
          </>
        }
      >
        {dosePump && (
          <div className="space-y-3">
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
            <p className="text-xs text-muted-foreground tabular-nums">
              Product: <strong>{dosePump.product}</strong> · Est. run time:{" "}
              {(doseMl / Math.max(0.1, dosePump.calibrated_ml_per_s)).toFixed(1)}s
            </p>
          </div>
        )}
      </Dialog>
    </div>
  );
}
