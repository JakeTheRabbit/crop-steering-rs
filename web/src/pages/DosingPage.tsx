import * as React from "react";
import { Beaker, Droplet, FlaskConical, Gauge, Wrench } from "lucide-react";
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
  const { room, dosing_pumps } = bundle;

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
            <Card>
              <CardContent className="p-5 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    Feed Reservoir Level
                  </span>
                  <Gauge className="h-4 w-4 text-muted-foreground" />
                </div>
                <div className="text-2xl font-semibold tabular-nums">
                  {room.env.tank_level_pct?.toFixed(0) ?? "—"}%
                  <span className="ml-2 text-sm font-normal text-muted-foreground">
                    ({room.env.tank_litres?.toFixed(0) ?? "—"} /{" "}
                    {room.env.tank_capacity_l} L)
                  </span>
                </div>
                <Progress value={room.env.tank_level_pct ?? 0} />
                <p className="text-xs text-muted-foreground">
                  Minimum safety cutoff: {room.tank_min_pct}% (CS-901)
                </p>
              </CardContent>
            </Card>

            <Card>
              <CardContent className="p-5 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    Feed EC
                  </span>
                  <FlaskConical className="h-4 w-4 text-sky-500" />
                </div>
                <div className="text-2xl font-semibold tabular-nums">
                  {room.env.feed_ec?.toFixed(2) ?? "—"} mS/cm
                </div>
                <p className="text-xs text-muted-foreground tabular-nums">
                  Allowed band: {room.feed_ec_min.toFixed(1)} –{" "}
                  {room.feed_ec_max.toFixed(1)} mS/cm
                </p>
              </CardContent>
            </Card>

            <Card>
              <CardContent className="p-5 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    Feed pH
                  </span>
                  <Beaker className="h-4 w-4 text-emerald-500" />
                </div>
                <div className="text-2xl font-semibold tabular-nums">
                  {room.env.feed_ph?.toFixed(2) ?? "—"} pH
                </div>
                <p className="text-xs text-muted-foreground tabular-nums">
                  Allowed band: {room.feed_ph_min.toFixed(1)} –{" "}
                  {room.feed_ph_max.toFixed(1)} pH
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
                  <Card key={pump.id}>
                    <CardHeader className="pb-3">
                      <div className="flex items-start justify-between gap-2">
                        <div>
                          <CardTitle className="text-base">{pump.name}</CardTitle>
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
                        onClick={() => {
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
