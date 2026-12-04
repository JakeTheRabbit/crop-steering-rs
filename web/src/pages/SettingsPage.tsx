import * as React from "react";
import { FastForward, RefreshCw, Search, Server, SunMoon } from "lucide-react";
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
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import type { AppSettings, HaEntity, OverviewResponse } from "@/lib/types";

interface SettingsPageProps {
  overview: OverviewResponse;
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function SettingsPage({
  overview,
  onRefresh,
  onNotify,
}: SettingsPageProps) {
  const [settings, setSettings] = React.useState<AppSettings | null>(null);
  const [token, setToken] = React.useState("");
  const [entityQuery, setEntityQuery] = React.useState("");
  const [entities, setEntities] = React.useState<HaEntity[]>([]);
  const [saving, setSaving] = React.useState(false);

  React.useEffect(() => {
    api.getSettings().then((r) => setSettings(r.settings));
    api.searchHaEntities("").then((r) => setEntities(r.entities));
  }, []);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    if (!settings) return;
    setSaving(true);
    try {
      const res = await api.saveSettings({
        demo_mode: settings.demo_mode,
        ha_url: settings.ha_url,
        ha_token: token || undefined,
        poll_interval_s: settings.poll_interval_s,
      });
      setSettings(res.settings);
      setToken("");
      onNotify("Settings saved (restart server to switch HA/Demo backend)");
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to save settings");
    } finally {
      setSaving(false);
    }
  }

  async function runSearch() {
    const res = await api.searchHaEntities(entityQuery);
    setEntities(res.entities);
  }

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">
          Settings & Hardware Connection
        </h1>
        <p className="text-sm text-muted-foreground">
          Connect directly to Home Assistant over REST/WebSocket, or test safely using the built-in physics simulator.
        </p>
      </div>

      <div className="grid gap-5 lg:grid-cols-2">
        {/* Home Assistant Connection */}
        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <Server className="h-4 w-4" /> Home Assistant Connection
            </CardTitle>
            <CardDescription>
              Currently running in{" "}
              <strong>
                {overview.demo_mode ? "Demo Simulator" : "Live Home Assistant"}
              </strong>{" "}
              mode.
            </CardDescription>
          </CardHeader>
          <CardContent>
            {settings && (
              <form onSubmit={save} className="space-y-4">
                <div className="flex items-center justify-between rounded-lg border p-3">
                  <div>
                    <p className="text-sm font-medium">Built-in Demo Simulator</p>
                    <p className="text-xs text-muted-foreground">
                      Simulated rooms, probes, valves, and plant transpiration
                    </p>
                  </div>
                  <Switch
                    checked={settings.demo_mode}
                    onCheckedChange={(v) =>
                      setSettings({ ...settings, demo_mode: v })
                    }
                  />
                </div>

                <div className="space-y-1.5">
                  <Label>Home Assistant URL</Label>
                  <Input
                    value={settings.ha_url}
                    onChange={(e) =>
                      setSettings({ ...settings, ha_url: e.target.value })
                    }
                    placeholder="http://homeassistant.local:8123"
                  />
                </div>

                <div className="space-y-1.5">
                  <div className="flex items-center justify-between">
                    <Label>Long-Lived Access Token</Label>
                    {settings.ha_token_configured && (
                      <Badge variant="success">Token saved</Badge>
                    )}
                  </div>
                  <Input
                    type="password"
                    value={token}
                    onChange={(e) => setToken(e.target.value)}
                    placeholder="Paste HA Long-Lived Access Token (optional)"
                  />
                </div>

                <div className="space-y-1.5">
                  <Label>Control Loop Poll Interval (seconds)</Label>
                  <Input
                    type="number"
                    min={5}
                    max={120}
                    value={settings.poll_interval_s}
                    onChange={(e) =>
                      setSettings({
                        ...settings,
                        poll_interval_s: Number(e.target.value),
                      })
                    }
                  />
                </div>

                <Button type="submit" disabled={saving}>
                  {saving ? "Saving..." : "Save Connection Settings"}
                </Button>
              </form>
            )}
          </CardContent>
        </Card>

        {/* Demo Simulator Playground */}
        <Card>
          <CardHeader>
            <CardTitle className="text-base">
              Simulator Controls & Room Safety
            </CardTitle>
            <CardDescription>
              Step simulated grow time forward to watch drybacks and automatic shots trigger live.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="flex flex-wrap gap-2">
              <Button
                variant="outline"
                size="sm"
                onClick={async () => {
                  await api.demoStep(30);
                  onNotify("Simulated +30 minutes of transpiration & control");
                  onRefresh();
                }}
              >
                <FastForward className="h-3.5 w-3.5" /> Simulate +30 min
              </Button>
              <Button
                variant="outline"
                size="sm"
                onClick={async () => {
                  await api.demoStep(120);
                  onNotify("Simulated +2 hours of grow time");
                  onRefresh();
                }}
              >
                <FastForward className="h-3.5 w-3.5" /> Simulate +2 hours
              </Button>
              {overview.rooms.map((b) => (
                <Button
                  key={b.room.id}
                  variant="outline"
                  size="sm"
                  onClick={async () => {
                    const r = await api.demoToggleLights(b.room.id);
                    onNotify(
                      `${b.room.name} lights ${r.lights_on ? "ON" : "OFF"}`,
                    );
                    onRefresh();
                  }}
                >
                  <SunMoon className="h-3.5 w-3.5" /> Toggle {b.room.name} Lights
                </Button>
              ))}
              <Button
                variant="destructive"
                size="sm"
                onClick={async () => {
                  await api.demoReset();
                  onNotify("Demo facility reset to initial state");
                  onRefresh();
                }}
              >
                <RefreshCw className="h-3.5 w-3.5" /> Reset Demo Data
              </Button>
            </div>

            {/* Entity Browser */}
            <div className="pt-4 border-t space-y-3">
              <Label>Inspect Mapped Entities ({entities.length})</Label>
              <div className="flex gap-2">
                <Input
                  placeholder="Search entity_id or name (e.g. valve, feed, pump)..."
                  value={entityQuery}
                  onChange={(e) => setEntityQuery(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && runSearch()}
                />
                <Button variant="outline" size="icon" onClick={runSearch}>
                  <Search className="h-4 w-4" />
                </Button>
              </div>
              <div className="max-h-56 overflow-y-auto divide-y rounded-lg border text-xs">
                {entities.map((ent) => (
                  <div
                    key={ent.entity_id}
                    className="flex items-center justify-between px-3 py-2"
                  >
                    <div className="min-w-0 pr-2">
                      <p className="font-mono truncate">{ent.entity_id}</p>
                      <p className="text-muted-foreground truncate">
                        {ent.friendly_name}
                      </p>
                    </div>
                    <Badge variant="outline" className="tabular-nums shrink-0">
                      {ent.state} {ent.unit_of_measurement ?? ""}
                    </Badge>
                  </div>
                ))}
              </div>
            </div>
          </CardContent>
        </Card>
      </div>
    </div>
  );
}
