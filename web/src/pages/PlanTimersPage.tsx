import * as React from "react";
import { Calendar, Clock, Download, Plus, Sparkles, Trash2, Upload } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input, Label } from "@/components/ui/input";
import { TabsList } from "@/components/ui/progress";
import { api } from "@/lib/api";
import type {
  GrowPlan,
  OverviewResponse,
  PlannedIntent,
  TimerProgram,
} from "@/lib/types";
import { fmtTime } from "@/lib/utils";

interface PlanTimersPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function PlanTimersPage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: PlanTimersPageProps) {
  const [tab, setTab] = React.useState("plan");
  const bundle =
    overview.rooms.find((b) => b.room.id === selectedRoomId) ??
    overview.rooms[0];

  const [projected, setProjected] = React.useState<PlannedIntent[]>([]);
  const [newName, setNewName] = React.useState("Lights-on Maintenance 4x");
  const [newFreq, setNewFreq] = React.useState(4);
  const [newDur, setNewDur] = React.useState(45);
  const [newZone, setNewZone] = React.useState(1);

  React.useEffect(() => {
    if (!bundle) return;
    api
      .projectedTimers(bundle.room.id)
      .then((r) => setProjected(r.intents))
      .catch(() => setProjected([]));
  }, [bundle?.room.id, bundle?.timers.length]);

  const fileRef = React.useRef<HTMLInputElement | null>(null);

  if (!bundle) return null;

  function exportRecipeJson() {
    if (!bundle.plan) return;
    const payload = {
      schema: "crop-steering-recipe/v1",
      exported_at: new Date().toISOString(),
      name: bundle.plan.name,
      substrate: bundle.plan.substrate,
      stages: bundle.plan.stages,
    };
    const blob = new Blob([JSON.stringify(payload, null, 2)], {
      type: "application/json",
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${bundle.plan.name.toLowerCase().replace(/[^a-z0-9]+/g, "-")}.recipe.json`;
    a.click();
    URL.revokeObjectURL(url);
    onNotify(`Exported "${bundle.plan.name}" Cultivar Steering Recipe JSON`);
  }

  async function importRecipeFile(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    try {
      const txt = await file.text();
      const parsed = JSON.parse(txt);
      if (!Array.isArray(parsed.stages) || parsed.stages.length === 0) {
        throw new Error("Recipe JSON must include a non-empty 'stages' array");
      }
      const nextPlan: GrowPlan = {
        id: bundle.plan?.id ?? "",
        room_id: bundle.room.id,
        name: String(parsed.name || file.name.replace(/\.json$/i, "")),
        substrate: parsed.substrate ?? bundle.room.substrate,
        armed: false,
        stages: parsed.stages,
        updated_at: new Date().toISOString(),
      };
      await api.savePlan(bundle.room.id, nextPlan);
      onNotify(`Imported recipe "${nextPlan.name}" (${nextPlan.stages.length} stages)`);
      onRefresh();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Invalid recipe JSON");
    } finally {
      if (fileRef.current) fileRef.current.value = "";
    }
  }

  async function applyStage(stageName: string) {
    try {
      const res = await api.applyPlanStage(bundle.room.id, stageName);
      onNotify(
        `Applied stage "${stageName}" to ${res.zones_updated} zones in ${bundle.room.name}`,
      );
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to apply stage");
    }
  }

  async function addSimpleTimer(e: React.FormEvent) {
    e.preventDefault();
    const prog: TimerProgram = {
      id: "",
      room_id: bundle.room.id,
      name: newName,
      kind: "simple",
      zones: [newZone],
      duration_s: newDur,
      active: true,
      window: { kind: "lights_on" },
      frequency_per_day: newFreq,
    };
    try {
      await api.upsertTimer(bundle.room.id, prog);
      onNotify(`Saved timer program "${newName}"`);
      onRefresh();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Invalid timer program");
    }
  }

  async function removeTimer(id: string) {
    await api.deleteTimer(bundle.room.id, id);
    onNotify("Deleted timer program");
    onRefresh();
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">
            Grow Plan & Timers · {bundle.room.name}
          </h1>
          <p className="text-sm text-muted-foreground">
            Stage-based crop steering schedules and deterministic timer programs.
          </p>
        </div>
        <TabsList
          value={tab}
          onChange={setTab}
          items={[
            { value: "plan", label: "Grow Plan" },
            { value: "timers", label: "Timer Programs", badge: bundle.timers.length },
          ]}
        />
      </div>

      {tab === "plan" ? (
        <div className="space-y-4">
          {bundle.plan ? (
            <>
              <Card>
                <CardHeader className="pb-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <CardTitle className="text-base flex items-center gap-2">
                        <Calendar className="h-4 w-4" />
                        {bundle.plan.name}
                      </CardTitle>
                      <CardDescription>
                        Active room stage: <strong>{bundle.room.grow_stage}</strong>{" "}
                        (Day {bundle.room.grow_day} / {bundle.room.grow_total_days})
                      </CardDescription>
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <Badge variant={bundle.plan.armed ? "success" : "secondary"}>
                        {bundle.plan.armed ? "Armed" : "Draft"}
                      </Badge>
                      <Button
                        variant="outline"
                        size="sm"
                        className="h-7 text-xs"
                        onClick={exportRecipeJson}
                      >
                        <Download className="h-3.5 w-3.5" /> Export Recipe JSON
                      </Button>
                      <input
                        ref={fileRef}
                        type="file"
                        accept=".json,application/json"
                        className="hidden"
                        onChange={importRecipeFile}
                      />
                      <Button
                        variant="outline"
                        size="sm"
                        className="h-7 text-xs"
                        onClick={() => fileRef.current?.click()}
                      >
                        <Upload className="h-3.5 w-3.5" /> Import Recipe
                      </Button>
                    </div>
                  </div>
                </CardHeader>
              </Card>

              <div className="grid gap-4 md:grid-cols-3">
                {bundle.plan.stages.map((st) => {
                  const isCurrent =
                    bundle.room.grow_stage.toLowerCase() ===
                      st.name.toLowerCase() ||
                    (bundle.room.grow_day >= st.start_day &&
                      bundle.room.grow_day <= st.end_day);

                  return (
                    <Card
                      key={st.name}
                      className={isCurrent ? "border-primary/60" : ""}
                    >
                      <CardHeader className="pb-3">
                        <div className="flex items-center justify-between">
                          <Badge
                            variant={
                              st.steering === "generative" ? "warning" : "success"
                            }
                            className="capitalize"
                          >
                            {st.steering}
                          </Badge>
                          <span className="text-xs text-muted-foreground tabular-nums">
                            Days {st.start_day}–{st.end_day}
                          </span>
                        </div>
                        <CardTitle className="text-base mt-2">
                          {st.name}
                        </CardTitle>
                      </CardHeader>
                      <CardContent className="space-y-3 text-sm tabular-nums">
                        <div className="grid grid-cols-2 gap-2 text-xs">
                          <div className="rounded-md bg-muted/60 p-2">
                            <span className="text-muted-foreground block">
                              P1 Target
                            </span>
                            <strong>{st.p1_target}% VWC</strong>
                          </div>
                          <div className="rounded-md bg-muted/60 p-2">
                            <span className="text-muted-foreground block">
                              P2 Re-water
                            </span>
                            <strong>{st.p2_threshold}% VWC</strong>
                          </div>
                          <div className="rounded-md bg-muted/60 p-2">
                            <span className="text-muted-foreground block">
                              Dryback
                            </span>
                            <strong>{st.dryback_target}%</strong>
                          </div>
                          <div className="rounded-md bg-muted/60 p-2">
                            <span className="text-muted-foreground block">
                              P2 EC / Shot
                            </span>
                            <strong>
                              {st.ec_target_p2} mS · {st.p2_shot_size}%
                            </strong>
                          </div>
                        </div>

                        <Button
                          variant={isCurrent ? "default" : "outline"}
                          size="sm"
                          className="w-full"
                          onClick={() => applyStage(st.name)}
                        >
                          <Sparkles className="h-3.5 w-3.5" /> Apply Stage to
                          All Zones
                        </Button>
                      </CardContent>
                    </Card>
                  );
                })}
              </div>
            </>
          ) : (
            <Card>
              <CardContent className="p-8 text-center text-sm text-muted-foreground">
                No multi-stage grow plan configured for {bundle.room.name} yet.
                Switch to Flower Room 1 to inspect the 9-week Athena Rockwool plan.
              </CardContent>
            </Card>
          )}
        </div>
      ) : (
        <div className="grid gap-4 lg:grid-cols-2">
          <Card>
            <CardHeader>
              <CardTitle className="text-base">Add Timer Program</CardTitle>
              <CardDescription>
                Runs on zones set to Timer mode, evenly spaced across lights-on.
              </CardDescription>
            </CardHeader>
            <CardContent>
              <form onSubmit={addSimpleTimer} className="space-y-3">
                <div className="space-y-1">
                  <Label>Program Name</Label>
                  <Input
                    value={newName}
                    onChange={(e) => setNewName(e.target.value)}
                    required
                  />
                </div>
                <div className="grid grid-cols-3 gap-3">
                  <div className="space-y-1">
                    <Label>Zone #</Label>
                    <Input
                      type="number"
                      min={1}
                      value={newZone}
                      onChange={(e) => setNewZone(Number(e.target.value))}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>Shots / Day</Label>
                    <Input
                      type="number"
                      min={1}
                      max={24}
                      value={newFreq}
                      onChange={(e) => setNewFreq(Number(e.target.value))}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>Duration (s)</Label>
                    <Input
                      type="number"
                      min={5}
                      max={600}
                      value={newDur}
                      onChange={(e) => setNewDur(Number(e.target.value))}
                    />
                  </div>
                </div>
                <Button type="submit" size="sm">
                  <Plus className="h-4 w-4" /> Save Timer Program
                </Button>
              </form>

              <div className="mt-5 pt-4 border-t space-y-2">
                {bundle.timers.length === 0 ? (
                  <p className="text-xs text-muted-foreground">
                    No timer programs saved for this room.
                  </p>
                ) : (
                  bundle.timers.map((t) => (
                    <div
                      key={t.id}
                      className="flex items-center justify-between rounded-lg border p-3 text-sm"
                    >
                      <div>
                        <p className="font-medium">{t.name}</p>
                        <p className="text-xs text-muted-foreground tabular-nums">
                          Zones {t.zones.join(", ")} · {t.duration_s}s ·{" "}
                          {t.kind}
                        </p>
                      </div>
                      <Button
                        variant="ghost"
                        size="icon"
                        onClick={() => removeTimer(t.id)}
                      >
                        <Trash2 className="h-4 w-4 text-muted-foreground" />
                      </Button>
                    </div>
                  ))
                )}
              </div>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle className="text-base flex items-center gap-2">
                <Clock className="h-4 w-4" /> Next 24h Projected Shots
              </CardTitle>
              <CardDescription>
                Computed directly by the pure Rust timer projection engine.
              </CardDescription>
            </CardHeader>
            <CardContent className="divide-y text-sm">
              {projected.length === 0 ? (
                <p className="text-sm text-muted-foreground py-4">
                  No scheduled timer shots in the next 24 hours.
                </p>
              ) : (
                projected.slice(0, 12).map((p, i) => (
                  <div
                    key={`${p.program_id}-${i}`}
                    className="flex items-center justify-between py-2 tabular-nums"
                  >
                    <div>
                      <span className="font-medium">{p.program_name}</span>
                      <span className="ml-2 text-xs text-muted-foreground">
                        Zone {p.zone_id}
                      </span>
                    </div>
                    <div className="text-xs text-muted-foreground">
                      {p.duration_s}s at{" "}
                      <strong className="text-foreground">{fmtTime(p.at)}</strong>
                    </div>
                  </div>
                ))
              )}
            </CardContent>
          </Card>
        </div>
      )}
    </div>
  );
}
