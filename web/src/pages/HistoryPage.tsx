import * as React from "react";
import { Award, BarChart3, BookmarkPlus, RotateCcw } from "lucide-react";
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
  ChangeLogEntry,
  GrowRun,
  OverviewResponse,
  ShotEvent,
  ZoneAnalyticsRow,
} from "@/lib/types";
import { fmtDateTime } from "@/lib/utils";

interface HistoryPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function HistoryPage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: HistoryPageProps) {
  const [tab, setTab] = React.useState("shots");
  const [shots, setShots] = React.useState<ShotEvent[]>([]);
  const [changes, setChanges] = React.useState<ChangeLogEntry[]>([]);
  const [runs, setRuns] = React.useState<GrowRun[]>([]);
  const [analytics, setAnalytics] = React.useState<ZoneAnalyticsRow[]>([]);

  const [runName, setRunName] = React.useState("");
  const [cultivar, setCultivar] = React.useState("");

  const activeRoom =
    overview.rooms.find((b) => b.room.id === selectedRoomId)?.room ??
    overview.rooms[0]?.room;

  const load = React.useCallback(async () => {
    const rid = selectedRoomId === "all" ? undefined : selectedRoomId;
    const [sRes, cRes, rRes] = await Promise.all([
      api.listShots(rid, 100),
      api.listChanges(),
      api.listRuns(rid),
    ]);
    setShots(sRes.shots);
    setChanges(cRes.changes);
    setRuns(rRes.runs);
    if (activeRoom) {
      api
        .roomAnalytics(activeRoom.id)
        .then((a) => setAnalytics(a.zones))
        .catch(() => setAnalytics([]));
    }
  }, [selectedRoomId, activeRoom?.id]);

  React.useEffect(() => {
    load();
  }, [load]);

  async function revert(id: string) {
    try {
      await api.revertChange(id);
      onNotify("Reverted change and restored previous targets");
      load();
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Revert failed");
    }
  }

  async function markGolden(runId: string, name: string) {
    try {
      await api.setGoldenRun(runId);
      onNotify(`Pinned "${name}" as Golden Reference Run for Ghost Overlay`);
      load();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to set Golden Run");
    }
  }

  async function snapshotRun(e: React.FormEvent) {
    e.preventDefault();
    if (!activeRoom || !runName.trim()) return;
    try {
      await api.saveRun({
        room_id: activeRoom.id,
        name: runName.trim(),
        cultivar: cultivar.trim() || "Mixed",
      });
      setRunName("");
      setCultivar("");
      onNotify(`Saved grow run snapshot for ${activeRoom.name}`);
      load();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to save run");
    }
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">
            History, Analytics & Audit
          </h1>
          <p className="text-sm text-muted-foreground">
            Shot journal, dryback analytics, multi-run comparison, and reversible setting changes.
          </p>
        </div>
        <TabsList
          value={tab}
          onChange={setTab}
          items={[
            { value: "shots", label: "Shots", badge: shots.length },
            { value: "analytics", label: "Dryback Analytics" },
            { value: "runs", label: "Compare Runs", badge: runs.length },
            { value: "changes", label: "Change Log", badge: changes.length },
          ]}
        />
      </div>

      {tab === "shots" ? (
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="text-base">Irrigation Shot Journal</CardTitle>
          </CardHeader>
          <CardContent className="overflow-x-auto">
            <table className="w-full text-sm">
              <thead>
                <tr className="border-b text-left text-xs text-muted-foreground">
                  <th className="py-2 pr-4 font-medium">Time</th>
                  <th className="py-2 pr-4 font-medium">Zone</th>
                  <th className="py-2 pr-4 font-medium">Phase</th>
                  <th className="py-2 pr-4 font-medium">Reason</th>
                  <th className="py-2 pr-4 font-medium text-right">Duration</th>
                  <th className="py-2 pr-4 font-medium text-right">Cmd / Meter</th>
                  <th className="py-2 font-medium text-right">Flow</th>
                </tr>
              </thead>
              <tbody className="divide-y tabular-nums">
                {shots.map((s) => (
                  <tr key={s.id} className="hover:bg-muted/40">
                    <td className="py-2.5 pr-4 text-xs text-muted-foreground whitespace-nowrap">
                      {fmtDateTime(s.at)}
                    </td>
                    <td className="py-2.5 pr-4 font-medium whitespace-nowrap">
                      {s.zone_name}
                    </td>
                    <td className="py-2.5 pr-4">
                      <Badge variant="outline">{s.phase}</Badge>
                    </td>
                    <td className="py-2.5 pr-4 text-xs text-muted-foreground max-w-xs truncate">
                      {s.reason}
                    </td>
                    <td className="py-2.5 pr-4 text-right text-xs">
                      {s.duration_s}s
                    </td>
                    <td className="py-2.5 pr-4 text-right text-xs">
                      <strong>{s.commanded_l.toFixed(2)} L</strong>
                      {s.metered_l !== null && (
                        <span className="text-muted-foreground">
                          {" "}
                          / {s.metered_l.toFixed(2)} L
                        </span>
                      )}
                    </td>
                    <td className="py-2.5 text-right">
                      <Badge
                        variant={
                          s.flow_verdict === "ok"
                            ? "success"
                            : s.flow_verdict === "unmetered"
                              ? "secondary"
                              : "warning"
                        }
                        className="capitalize"
                      >
                        {s.flow_verdict}
                      </Badge>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </CardContent>
        </Card>
      ) : tab === "analytics" ? (
        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <BarChart3 className="h-4 w-4" /> 24h Dryback & Uptake Analytics ·{" "}
              {activeRoom?.name}
            </CardTitle>
            <CardDescription>
              Computed from live telemetry: overnight dryback %, daytime drying velocity, mL/plant, and Vmax plateau confidence.
            </CardDescription>
          </CardHeader>
          <CardContent className="overflow-x-auto">
            <table className="w-full text-sm">
              <thead>
                <tr className="border-b text-left text-xs text-muted-foreground">
                  <th className="py-2 pr-4 font-medium">Zone</th>
                  <th className="py-2 pr-4 font-medium text-right">Overnight DB</th>
                  <th className="py-2 pr-4 font-medium text-right">Day Rate</th>
                  <th className="py-2 pr-4 font-medium text-right">Min–Max VWC</th>
                  <th className="py-2 pr-4 font-medium text-right">Avg EC</th>
                  <th className="py-2 pr-4 font-medium text-right">Water / Plant</th>
                  <th className="py-2 font-medium text-right">Detected Vmax</th>
                </tr>
              </thead>
              <tbody className="divide-y tabular-nums">
                {analytics.map((row) => (
                  <tr key={row.zone_id}>
                    <td className="py-3 pr-4 font-medium">{row.zone_name}</td>
                    <td className="py-3 pr-4 text-right">
                      {row.stats.avg_overnight_dryback_pct.toFixed(1)}%
                    </td>
                    <td className="py-3 pr-4 text-right">
                      {row.stats.avg_daytime_dryback_rate_pph.toFixed(2)} pts/h
                    </td>
                    <td className="py-3 pr-4 text-right text-xs text-muted-foreground">
                      {row.stats.min_vwc}% – {row.stats.max_vwc}%
                    </td>
                    <td className="py-3 pr-4 text-right">
                      {row.stats.avg_ec?.toFixed(2) ?? "—"} mS
                    </td>
                    <td className="py-3 pr-4 text-right">
                      <strong>{row.ml_per_plant} mL</strong>
                      <span className="text-xs text-muted-foreground ml-1">
                        ({row.daily_vol_l.toFixed(1)} L)
                      </span>
                    </td>
                    <td className="py-3 text-right">
                      {row.suggestion?.detected_vmax ? (
                        <Badge variant="info">
                          {row.suggestion.detected_vmax}% (
                          {Math.round(row.suggestion.confidence * 100)}%)
                        </Badge>
                      ) : (
                        <span className="text-xs text-muted-foreground">Learning</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </CardContent>
        </Card>
      ) : tab === "runs" ? (
        <div className="space-y-4">
          <div className="grid gap-4 md:grid-cols-2">
            {runs.map((r) => (
              <Card key={r.id} className={r.is_golden ? "border-purple-500/50" : ""}>
                <CardHeader className="pb-3">
                  <div className="flex items-center justify-between gap-2">
                    <CardTitle className="text-base flex items-center gap-2">
                      {r.name}
                    </CardTitle>
                    <div className="flex items-center gap-1.5">
                      {r.is_golden && (
                        <Badge variant="info">
                          <Award className="h-3 w-3" /> Golden
                        </Badge>
                      )}
                      <Badge variant="outline" className="capitalize">
                        {r.substrate}
                      </Badge>
                    </div>
                  </div>
                  <CardDescription>
                    {r.cultivar} · {r.total_days} days
                  </CardDescription>
                </CardHeader>
                <CardContent className="space-y-3">
                  <div className="grid grid-cols-4 gap-2 text-center text-xs tabular-nums">
                    <div className="rounded-md bg-muted/60 p-2">
                      <span className="text-muted-foreground block">Avg VWC</span>
                      <strong>{r.avg_vwc}%</strong>
                    </div>
                    <div className="rounded-md bg-muted/60 p-2">
                      <span className="text-muted-foreground block">Avg EC</span>
                      <strong>{r.avg_ec} mS</strong>
                    </div>
                    <div className="rounded-md bg-muted/60 p-2">
                      <span className="text-muted-foreground block">Dryback</span>
                      <strong>{r.avg_dryback_pct}%</strong>
                    </div>
                    <div className="rounded-md bg-muted/60 p-2">
                      <span className="text-muted-foreground block">Total Water</span>
                      <strong>{r.total_water_l} L</strong>
                    </div>
                  </div>
                  {r.notes && (
                    <p className="text-xs text-muted-foreground">{r.notes}</p>
                  )}
                  <div className="flex items-center justify-between pt-1">
                    <span className="text-[11px] text-muted-foreground">
                      {r.reference_curve && r.reference_curve.length > 0
                        ? `${r.reference_curve.length}-pt 24h ghost curve saved`
                        : "Captures live 24h curve when pinned"}
                    </span>
                    {!r.is_golden && (
                      <Button
                        size="sm"
                        variant="outline"
                        className="h-7 text-xs"
                        onClick={() => markGolden(r.id, r.name)}
                      >
                        <Award className="h-3.5 w-3.5" /> Set as Golden
                      </Button>
                    )}
                  </div>
                </CardContent>
              </Card>
            ))}
          </div>

          {activeRoom && (
            <Card>
              <CardHeader className="pb-3">
                <CardTitle className="text-base">
                  Save Current Run Snapshot ({activeRoom.name})
                </CardTitle>
              </CardHeader>
              <CardContent>
                <form
                  onSubmit={snapshotRun}
                  className="flex flex-wrap items-end gap-3"
                >
                  <div className="space-y-1 flex-1 min-w-48">
                    <Label>Run Name</Label>
                    <Input
                      placeholder="e.g. Batch #16 · Winter Run"
                      value={runName}
                      onChange={(e) => setRunName(e.target.value)}
                      required
                    />
                  </div>
                  <div className="space-y-1 w-48">
                    <Label>Cultivar</Label>
                    <Input
                      placeholder="e.g. Permanent Marker"
                      value={cultivar}
                      onChange={(e) => setCultivar(e.target.value)}
                    />
                  </div>
                  <Button type="submit" size="sm">
                    <BookmarkPlus className="h-4 w-4" /> Save Run
                  </Button>
                </form>
              </CardContent>
            </Card>
          )}
        </div>
      ) : (
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="text-base">Configuration Audit Log</CardTitle>
          </CardHeader>
          <CardContent className="divide-y text-sm">
            {changes.length === 0 ? (
              <p className="py-6 text-center text-muted-foreground">
                No setting changes recorded yet.
              </p>
            ) : (
              changes.map((c) => (
                <div
                  key={c.id}
                  className="flex flex-wrap items-center justify-between gap-3 py-3"
                >
                  <div>
                    <div className="flex items-center gap-2">
                      <Badge variant="secondary">{c.entity_type}</Badge>
                      <span className="font-medium">{c.summary}</span>
                      {c.reverted && <Badge variant="outline">Reverted</Badge>}
                    </div>
                    <p className="mt-1 text-xs text-muted-foreground">
                      By {c.actor} · {fmtDateTime(c.created_at)}
                    </p>
                  </div>
                  {!c.reverted && c.entity_type === "zone_params" && (
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => revert(c.id)}
                    >
                      <RotateCcw className="h-3.5 w-3.5" /> Revert
                    </Button>
                  )}
                </div>
              ))
            )}
          </CardContent>
        </Card>
      )}
    </div>
  );
}
