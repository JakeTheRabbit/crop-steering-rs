import * as React from "react";
import { BellPlus, CheckCircle2, Search, Trash2 } from "lucide-react";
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
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import type { AlertRecord, AlertRule, ErrorCodeInfo } from "@/lib/types";
import { fmtDateTime } from "@/lib/utils";

interface AlertsPageProps {
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function AlertsPage({ onRefresh, onNotify }: AlertsPageProps) {
  const [tab, setTab] = React.useState("active");
  const [alerts, setAlerts] = React.useState<AlertRecord[]>([]);
  const [rules, setRules] = React.useState<AlertRule[]>([]);
  const [codes, setCodes] = React.useState<ErrorCodeInfo[]>([]);
  const [query, setQuery] = React.useState("");

  // New rule state
  const [ruleName, setRuleName] = React.useState("Low VWC Alert");
  const [metric, setMetric] = React.useState("vwc_low");
  const [threshold, setThreshold] = React.useState(45);
  const [notifyTarget, setNotifyTarget] = React.useState("");

  const load = React.useCallback(async () => {
    const [aRes, rRes, cRes] = await Promise.all([
      api.listAlerts(false),
      api.listAlertRules(),
      api.errorCodes(),
    ]);
    setAlerts(aRes.alerts);
    setRules(rRes.rules);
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

  async function createRule(e: React.FormEvent) {
    e.preventDefault();
    await api.upsertAlertRule({
      id: "",
      name: ruleName.trim() || "Custom Rule",
      enabled: true,
      room_id: null,
      metric,
      threshold,
      severity: "warning",
      cooldown_min: 30,
      notify_target: notifyTarget.trim() || null,
      last_fired_at: null,
    });
    onNotify(`Saved alert rule "${ruleName}"`);
    load();
  }

  async function toggleRule(rule: AlertRule, enabled: boolean) {
    await api.upsertAlertRule({ ...rule, enabled });
    load();
  }

  async function removeRule(id: string) {
    await api.deleteAlertRule(id);
    onNotify("Deleted alert rule");
    load();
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
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">
            Alerts, Rules & Error Codes
          </h1>
          <p className="text-sm text-muted-foreground">
            Active controller alerts, custom push/webhook notification rules, and the CS-xxx catalog.
          </p>
        </div>
        <TabsList
          value={tab}
          onChange={setTab}
          items={[
            { value: "active", label: "Alerts", badge: activeAlerts.length },
            { value: "rules", label: "Alert Rules", badge: rules.length },
            { value: "codes", label: "CS-xxx Codes" },
          ]}
        />
      </div>

      {tab === "active" ? (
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
      ) : tab === "rules" ? (
        <div className="grid gap-5 lg:grid-cols-2">
          <Card>
            <CardHeader>
              <CardTitle className="text-base">Create Custom Alert Rule</CardTitle>
              <CardDescription>
                Rules only send notifications — they never interfere with watering safety.
              </CardDescription>
            </CardHeader>
            <CardContent>
              <form onSubmit={createRule} className="space-y-3">
                <div className="space-y-1">
                  <Label>Rule Name</Label>
                  <Input
                    value={ruleName}
                    onChange={(e) => setRuleName(e.target.value)}
                    required
                  />
                </div>
                <div className="grid grid-cols-2 gap-3">
                  <div className="space-y-1">
                    <Label>Condition</Label>
                    <select
                      value={metric}
                      onChange={(e) => setMetric(e.target.value)}
                      className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm"
                    >
                      <option value="vwc_low">Zone VWC ≤ Threshold (%)</option>
                      <option value="ec_high">Zone Pore EC ≥ Threshold (mS)</option>
                      <option value="tank_low">Feed Tank ≤ Threshold (%)</option>
                      <option value="ph_high">Feed pH ≥ Threshold</option>
                      <option value="ph_low">Feed pH ≤ Threshold</option>
                    </select>
                  </div>
                  <div className="space-y-1">
                    <Label>Threshold</Label>
                    <Input
                      type="number"
                      step="0.1"
                      value={threshold}
                      onChange={(e) => setThreshold(Number(e.target.value))}
                    />
                  </div>
                </div>
                <div className="space-y-1">
                  <Label>HA Notify Service or Script (optional)</Label>
                  <Input
                    placeholder="e.g. notify.mobile_app_phone or script.my_alert"
                    value={notifyTarget}
                    onChange={(e) => setNotifyTarget(e.target.value)}
                  />
                </div>
                <Button type="submit" size="sm">
                  <BellPlus className="h-4 w-4" /> Add Rule
                </Button>
              </form>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle className="text-base">Configured Rules</CardTitle>
            </CardHeader>
            <CardContent className="space-y-2.5">
              {rules.map((r) => (
                <div
                  key={r.id}
                  className="flex items-center justify-between gap-3 rounded-lg border p-3 text-sm"
                >
                  <div className="min-w-0">
                    <p className="font-medium truncate">{r.name}</p>
                    <p className="text-xs text-muted-foreground tabular-nums">
                      {r.metric} @ {r.threshold} · cooldown {r.cooldown_min}m
                      {r.notify_target ? ` · ${r.notify_target}` : ""}
                    </p>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    <Switch
                      checked={r.enabled}
                      onCheckedChange={(v) => toggleRule(r, v)}
                    />
                    <Button
                      variant="ghost"
                      size="icon"
                      onClick={() => removeRule(r.id)}
                    >
                      <Trash2 className="h-4 w-4 text-muted-foreground" />
                    </Button>
                  </div>
                </div>
              ))}
            </CardContent>
          </Card>
        </div>
      ) : (
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <CardTitle className="text-base">
                  CS-xxx Alert Code Reference
                </CardTitle>
                <CardDescription>
                  Search by code (e.g. CS-301, CS-308, CS-617), symptom, or subsystem.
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
      )}
    </div>
  );
}
