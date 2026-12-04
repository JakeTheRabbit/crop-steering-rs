import * as React from "react";
import { CheckCircle2, Search } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { api } from "@/lib/api";
import type { AlertRecord, ErrorCodeInfo } from "@/lib/types";
import { fmtDateTime } from "@/lib/utils";

interface AlertsPageProps {
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function AlertsPage({ onRefresh, onNotify }: AlertsPageProps) {
  const [alerts, setAlerts] = React.useState<AlertRecord[]>([]);
  const [codes, setCodes] = React.useState<ErrorCodeInfo[]>([]);
  const [query, setQuery] = React.useState("");

  const load = React.useCallback(async () => {
    const [aRes, cRes] = await Promise.all([
      api.listAlerts(false),
      api.errorCodes(),
    ]);
    setAlerts(aRes.alerts);
    setCodes(cRes.codes);
  }, []);

  React.useEffect(() => {
    load();
  }, [load]);

  async function dismiss(id: string) {
    await api.dismissAlert(id);
    onNotify("Alert dismissed");
    load();
    onRefresh();
  }

  const filteredCodes = codes.filter((c) => {
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      c.code.toLowerCase().includes(q) ||
      c.title.toLowerCase().includes(q) ||
      c.category.toLowerCase().includes(q) ||
      c.summary.toLowerCase().includes(q)
    );
  });

  const activeAlerts = alerts.filter((a) => a.active);

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">
          Alerts & Error Codes
        </h1>
        <p className="text-sm text-muted-foreground">
          Active controller alerts and the complete CS-1xx to CS-9xx troubleshooting reference.
        </p>
      </div>

      {/* Active Alerts */}
      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">
            Active Alerts ({activeAlerts.length})
          </CardTitle>
        </CardHeader>
        <CardContent className="space-y-2">
          {activeAlerts.length === 0 ? (
            <div className="flex items-center gap-2 py-4 text-sm text-muted-foreground">
              <CheckCircle2 className="h-4 w-4 text-emerald-500" />
              No active alerts across any room.
            </div>
          ) : (
            activeAlerts.map((a) => (
              <div
                key={a.id}
                className="flex flex-wrap items-start justify-between gap-3 rounded-lg border p-4"
              >
                <div className="space-y-1">
                  <div className="flex items-center gap-2">
                    <Badge
                      variant={
                        a.severity === "critical"
                          ? "destructive"
                          : a.severity === "warning"
                            ? "warning"
                            : "info"
                      }
                    >
                      {a.code}
                    </Badge>
                    <span className="font-medium text-sm">{a.title}</span>
                  </div>
                  <p className="text-xs text-muted-foreground">{a.message}</p>
                  <p className="text-[11px] text-muted-foreground">
                    Raised {fmtDateTime(a.created_at)}
                  </p>
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => dismiss(a.id)}
                >
                  Dismiss
                </Button>
              </div>
            ))
          )}
        </CardContent>
      </Card>

      {/* Searchable Error Code Catalog */}
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <CardTitle className="text-base">
                CS-xxx Alert Code Reference
              </CardTitle>
              <CardDescription>
                Search by code (e.g. CS-301), symptom, or subsystem.
              </CardDescription>
            </div>
            <div className="relative w-full sm:w-64">
              <Search className="absolute left-2.5 top-2.5 h-4 w-4 text-muted-foreground" />
              <Input
                placeholder="Filter error codes..."
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                className="pl-8"
              />
            </div>
          </div>
        </CardHeader>
        <CardContent className="grid gap-3 md:grid-cols-2">
          {filteredCodes.map((c) => (
            <div key={c.code} className="rounded-lg border p-3.5 space-y-1.5">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Badge
                    variant={
                      c.severity === "critical"
                        ? "destructive"
                        : c.severity === "warning"
                          ? "warning"
                          : "secondary"
                    }
                  >
                    {c.code}
                  </Badge>
                  <span className="font-medium text-sm">{c.title}</span>
                </div>
                <span className="text-[11px] text-muted-foreground">
                  {c.category}
                </span>
              </div>
              <p className="text-xs text-muted-foreground">{c.summary}</p>
              <p className="text-xs">
                <strong className="font-medium">Action:</strong> {c.action}
              </p>
            </div>
          ))}
        </CardContent>
      </Card>
    </div>
  );
}
