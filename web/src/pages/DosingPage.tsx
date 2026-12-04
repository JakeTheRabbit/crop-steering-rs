import * as React from "react";
import { Beaker, Droplet, FlaskConical, Gauge } from "lucide-react";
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
import { api } from "@/lib/api";
import type { DosingPump, OverviewResponse } from "@/lib/types";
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

  const [dosePump, setDosePump] = React.useState<DosingPump | null>(null);
  const [doseMl, setDoseMl] = React.useState(150);
  const [running, setRunning] = React.useState(false);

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

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">
          Dosing & Feed Tank · {room.name}
        </h1>
        <p className="text-sm text-muted-foreground">
          Monitor feed water safety bands, reservoir levels, and stock tank dosing pumps.
        </p>
      </div>

      {/* Feed Tank KPIs */}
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

      {/* Dosing Pumps & Stock Tanks */}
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

      {/* Confirmed Dose Dialog */}
      <Dialog
        open={dosePump !== null}
        onOpenChange={(o) => !o && setDosePump(null)}
        title={dosePump ? `Confirm Dose · ${dosePump.name}` : "Confirm Dose"}
        description="Irrigation is automatically held during dosing. Volume is bounded to 1–5000 mL."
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
