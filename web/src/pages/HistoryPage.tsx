import * as React from "react";
import { RotateCcw } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { TabsList } from "@/components/ui/progress";
import { api } from "@/lib/api";
import type { ChangeLogEntry, ShotEvent } from "@/lib/types";
import { fmtDateTime } from "@/lib/utils";

interface HistoryPageProps {
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function HistoryPage({
  selectedRoomId,
  onRefresh,
  onNotify,
}: HistoryPageProps) {
  const [tab, setTab] = React.useState("shots");
  const [shots, setShots] = React.useState<ShotEvent[]>([]);
  const [changes, setChanges] = React.useState<ChangeLogEntry[]>([]);

  const load = React.useCallback(async () => {
    const [sRes, cRes] = await Promise.all([
      api.listShots(selectedRoomId === "all" ? undefined : selectedRoomId, 100),
      api.listChanges(),
    ]);
    setShots(sRes.shots);
    setChanges(cRes.changes);
  }, [selectedRoomId]);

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

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">
            History & Audit Log
          </h1>
          <p className="text-sm text-muted-foreground">
            Every irrigation shot with flow reconciliation, plus reversible setting changes.
          </p>
        </div>
        <TabsList
          value={tab}
          onChange={setTab}
          items={[
            { value: "shots", label: "Shot Journal", badge: shots.length },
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
      ) : (
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="text-base">Configuration Audit Log</CardTitle>
          </CardHeader>
          <CardContent className="divide-y text-sm">
            {changes.length === 0 ? (
              <p className="py-6 text-center text-muted-foreground">
                No setting changes recorded yet. Edit a target on the Targets page to see reversible history here.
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
