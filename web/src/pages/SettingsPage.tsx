import * as React from "react";
import {
  Bot,
  Copy,
  FastForward,
  Plus,
  RefreshCw,
  Search,
  Server,
  ShieldCheck,
  SunMoon,
  Wifi,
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
import { Input, Label } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import type {
  AppSettings,
  HaEntity,
  OverviewResponse,
  SubstrateProfile,
} from "@/lib/types";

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
  const [aiKey, setAiKey] = React.useState("");
  const [entityQuery, setEntityQuery] = React.useState("");
  const [entities, setEntities] = React.useState<HaEntity[]>([]);
  const [blueprintYaml, setBlueprintYaml] = React.useState("");
  const [saving, setSaving] = React.useState(false);
  const [testingHa, setTestingHa] = React.useState(false);

  // Create Room state
  const [newRoomName, setNewRoomName] = React.useState("");
  const [newRoomSubstrate, setNewRoomSubstrate] =
    React.useState<SubstrateProfile>("rockwool");
  const [newRoomZones, setNewRoomZones] = React.useState(4);

  React.useEffect(() => {
    api
      .getSettings()
      .then((r) => setSettings(r.settings))
      .catch((e) => onNotify(e instanceof Error ? e.message : "Settings could not be read"));
    api
      .searchHaEntities("")
      .then((r) => setEntities(r.entities))
      .catch(() => setEntities([]));
    api
      .watchdogBlueprint()
      .then((r) => setBlueprintYaml(r.yaml))
      .catch(() => setBlueprintYaml(""));
  }, []);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    if (!settings) return;
    setSaving(true);
    try {
      const res = await api.saveSettings({
        ha_url: settings.ha_url,
        ha_token: token || undefined,
        poll_interval_s: settings.poll_interval_s,
        webhook_url: settings.webhook_url,
        ai_enabled: settings.ai_enabled,
        ai_api_url: settings.ai_api_url,
        ai_model: settings.ai_model,
        ai_daily_budget_calls: settings.ai_daily_budget_calls,
        ai_api_key: aiKey || undefined,
      });
      setSettings(res.settings);
      setToken("");
      setAiKey("");
      onNotify(
        res.restart_required
          ? "Saved. Restart the controller to use the new Home Assistant connection."
          : "Settings saved",
      );
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to save settings");
    } finally {
      setSaving(false);
    }
  }

  async function testConnection() {
    if (!settings) return;
    setTestingHa(true);
    try {
      const res = await api.testHaConnection(
        settings.ha_url,
        token || undefined,
      );
      onNotify(
        res.connected
          ? "Home Assistant API reachable & authenticated!"
          : (res.problem ?? "Could not connect to Home Assistant. Check the address and the token."),
      );
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Connection test failed");
    } finally {
      setTestingHa(false);
    }
  }

  async function createNewRoom(e: React.FormEvent) {
    e.preventDefault();
    if (!newRoomName.trim()) return;
    try {
      const res = await api.createRoom({
        name: newRoomName.trim(),
        substrate: newRoomSubstrate,
        zones: newRoomZones,
      });
      setNewRoomName("");
      onNotify(
        `Created "${res.room.name}" with ${res.zones_created} zones (Watering starts OFF for safety)`,
      );
      onRefresh();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to create room");
    }
  }

  async function runSearch() {
    try {
      const res = await api.searchHaEntities(entityQuery);
      setEntities(res.entities);
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Entities could not be read");
    }
  }

  async function copyBlueprint() {
    await navigator.clipboard.writeText(blueprintYaml);
    onNotify("Copied Home Assistant CS-617 Dead-Man Watchdog Blueprint YAML");
  }

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">
          Settings, Hardware & Safety
        </h1>
        <p className="text-sm text-muted-foreground">
          Connect Home Assistant, deploy the external CS-617 dead-man watchdog blueprint, configure optional AI advisor & webhooks, or add grow rooms.
        </p>
      </div>

      <div className="grid gap-5 lg:grid-cols-2">
        {/* Home Assistant + AI + Webhook Connection */}
        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <Server className="h-4 w-4" /> Home Assistant & Integrations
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
                <div className="space-y-1.5">
                  <Label>Home Assistant URL</Label>
                  <div className="flex gap-2">
                    <Input
                      value={settings.ha_url}
                      onChange={(e) =>
                        setSettings({ ...settings, ha_url: e.target.value })
                      }
                      placeholder="http://homeassistant.local:8123"
                    />
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={testingHa}
                      onClick={testConnection}
                    >
                      <Wifi className="h-3.5 w-3.5" /> Test
                    </Button>
                  </div>
                </div>

                <div className="space-y-1.5">
                  <div className="flex items-center justify-between">
                    <Label>HA Long-Lived Access Token</Label>
                    {settings.ha_token_configured && (
                      <Badge variant="success">Token saved</Badge>
                    )}
                  </div>
                  <Input
                    type="password"
                    value={token}
                    onChange={(e) => setToken(e.target.value)}
                    placeholder="Paste HA Long-Lived Access Token"
                  />
                </div>

                <div className="grid grid-cols-2 gap-3">
                  <div className="space-y-1.5">
                    <Label>Poll Interval (seconds)</Label>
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
                  <div className="space-y-1.5">
                    <Label>Alert Webhook URL (Slack/Discord)</Label>
                    <Input
                      value={settings.webhook_url}
                      onChange={(e) =>
                        setSettings({ ...settings, webhook_url: e.target.value })
                      }
                      placeholder="https://hooks.slack.com/..."
                    />
                  </div>
                </div>

                {/* Optional Read-Only AI Advisor */}
                <div className="pt-3 border-t space-y-3">
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                      <Bot className="h-4 w-4 text-muted-foreground" />
                      <div>
                        <p className="text-sm font-medium">
                          Optional AI Advisor (Read-Only)
                        </p>
                        <p className="text-xs text-muted-foreground">
                          Never controls pumps/valves; {settings.ai_calls_today}/
                          {settings.ai_daily_budget_calls} calls today
                        </p>
                      </div>
                    </div>
                    <Switch
                      checked={settings.ai_enabled}
                      onCheckedChange={(v) =>
                        setSettings({ ...settings, ai_enabled: v })
                      }
                    />
                  </div>

                  {settings.ai_enabled && (
                    <div className="grid grid-cols-2 gap-3">
                      <div className="space-y-1">
                        <div className="flex justify-between">
                          <Label>Anthropic API Key</Label>
                          {settings.ai_key_configured && (
                            <Badge variant="success">Saved</Badge>
                          )}
                        </div>
                        <Input
                          type="password"
                          value={aiKey}
                          onChange={(e) => setAiKey(e.target.value)}
                          placeholder="sk-ant-..."
                        />
                      </div>
                      <div className="space-y-1">
                        <Label>Daily Call Budget</Label>
                        <Input
                          type="number"
                          min={1}
                          max={200}
                          value={settings.ai_daily_budget_calls}
                          onChange={(e) =>
                            setSettings({
                              ...settings,
                              ai_daily_budget_calls: Number(e.target.value),
                            })
                          }
                        />
                      </div>
                    </div>
                  )}
                </div>

                <Button type="submit" disabled={saving}>
                  {saving ? "Saving..." : "Save Settings"}
                </Button>
              </form>
            )}
          </CardContent>
        </Card>

        {/* Right Column: Add Room + External CS-617 Watchdog Blueprint + Simulator */}
        <div className="space-y-5">
          {/* Add Room */}
          <Card>
            <CardHeader className="pb-3">
              <CardTitle className="text-base">Add New Grow Room</CardTitle>
              <CardDescription>
                Pre-loads substrate defaults and starts with Watering OFF for safe commissioning.
              </CardDescription>
            </CardHeader>
            <CardContent>
              <form
                onSubmit={createNewRoom}
                className="grid grid-cols-1 sm:grid-cols-4 gap-2.5 items-end"
              >
                <div className="space-y-1 sm:col-span-2">
                  <Label>Room Name</Label>
                  <Input
                    placeholder="e.g. Flower Room 2"
                    value={newRoomName}
                    onChange={(e) => setNewRoomName(e.target.value)}
                    required
                  />
                </div>
                <div className="space-y-1">
                  <Label>Substrate</Label>
                  <select
                    value={newRoomSubstrate}
                    onChange={(e) =>
                      setNewRoomSubstrate(e.target.value as SubstrateProfile)
                    }
                    className="h-9 w-full rounded-md border border-input bg-background px-2 text-sm"
                  >
                    <option value="rockwool">Rockwool</option>
                    <option value="coco">Coco</option>
                    <option value="generic">Generic</option>
                  </select>
                </div>
                <div className="space-y-1">
                  <Label>Zones</Label>
                  <Input
                    type="number"
                    min={1}
                    max={24}
                    value={newRoomZones}
                    onChange={(e) => setNewRoomZones(Number(e.target.value))}
                  />
                </div>
                <div className="sm:col-span-4">
                  <Button type="submit" size="sm">
                    <Plus className="h-4 w-4" /> Create Room
                  </Button>
                </div>
              </form>
            </CardContent>
          </Card>

          {!overview.demo_mode && <ImportPythonCard onRefresh={onRefresh} onNotify={onNotify} />}

          {/* External HA CS-617 Dead-Man Watchdog Blueprint */}
          <Card>
            <CardHeader className="pb-3">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <CardTitle className="text-base flex items-center gap-2">
                    <ShieldCheck className="h-4 w-4 text-emerald-500" />{" "}
                    External HA Watchdog Blueprint (CS-617)
                  </CardTitle>
                  <CardDescription>
                    Independent Home Assistant dead-man shutoff if this server crashes mid-shot.
                  </CardDescription>
                </div>
                <Button size="sm" variant="outline" onClick={copyBlueprint}>
                  <Copy className="h-3.5 w-3.5" /> Copy YAML
                </Button>
              </div>
            </CardHeader>
            <CardContent>
              <pre className="max-h-36 overflow-auto rounded-lg bg-muted/60 p-3 text-[11px] font-mono">
                {blueprintYaml || "Loading blueprint..."}
              </pre>
            </CardContent>
          </Card>

          {/* Demo Simulator + Entity Search */}
          <Card>
            <CardHeader className="pb-3">
              <CardTitle className="text-base">
                {overview.demo_mode ? "Simulator Controls & Entity Browser" : "Entity Browser"}
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-4">
              {overview.demo_mode && (
                <div className="flex flex-wrap gap-2">
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={async () => {
                      await api.demoStep(30);
                      onNotify("Simulated +30m");
                      onRefresh();
                    }}
                  >
                    <FastForward className="h-3.5 w-3.5" /> +30m
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={async () => {
                      await api.demoStep(120);
                      onNotify("Simulated +2h");
                      onRefresh();
                    }}
                  >
                    <FastForward className="h-3.5 w-3.5" /> +2h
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
                      <SunMoon className="h-3.5 w-3.5" /> {b.room.name} Lights
                    </Button>
                  ))}
                  <Button
                    variant="destructive"
                    size="sm"
                    onClick={async () => {
                      await api.demoReset();
                      onNotify("Demo facility reset");
                      onRefresh();
                    }}
                  >
                    <RefreshCw className="h-3.5 w-3.5" /> Reset Demo
                  </Button>
                </div>
              )}

              <div className="pt-3 border-t space-y-2.5">
                <div className="flex gap-2">
                  <Input
                    placeholder="Search entities (valve, feed, pump, sensor)..."
                    value={entityQuery}
                    onChange={(e) => setEntityQuery(e.target.value)}
                    onKeyDown={(e) => e.key === "Enter" && runSearch()}
                  />
                  <Button variant="outline" size="icon" onClick={runSearch}>
                    <Search className="h-4 w-4" />
                  </Button>
                </div>
                <div className="max-h-40 overflow-y-auto divide-y rounded-lg border text-xs">
                  {entities.map((ent) => (
                    <div
                      key={ent.entity_id}
                      className="flex items-center justify-between px-3 py-1.5"
                    >
                      <span className="font-mono truncate pr-2">
                        {ent.entity_id}
                      </span>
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
    </div>
  );
}

/** Copies the Python controller's rooms in. They always start in shadow with watering off. */
function ImportPythonCard({
  onRefresh,
  onNotify,
}: {
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}) {
  const [room, setRoom] = React.useState("");
  const [options, setOptions] = React.useState("");
  const [replace, setReplace] = React.useState(false);
  const [missing, setMissing] = React.useState(0);
  const [incomplete, setIncomplete] = React.useState(false);
  const [busy, setBusy] = React.useState(false);
  const [report, setReport] = React.useState<string | null>(null);

  async function run(write: boolean) {
    setBusy(true);
    try {
      const res = await api.importPython({
        room: room.trim() || undefined,
        options: options.trim() ? JSON.parse(options) : undefined,
        write,
        replace,
        incomplete,
      });
      setReport(res.report);
      setMissing(res.missing.length);
      if (res.saved) {
        onNotify(`Imported ${res.room_id} in shadow, watering off`);
        onRefresh();
      }
    } catch (e) {
      setReport(
        e instanceof SyntaxError
          ? "The add-on options are not valid JSON"
          : e instanceof Error
            ? e.message
            : "The import failed",
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card>
      <CardHeader className="pb-3">
        <CardTitle className="text-base">Import a Room from the Python Controller</CardTitle>
        <CardDescription>
          Reads its settings from Home Assistant and changes nothing there. The room starts in shadow
          with watering off.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        <div className="space-y-1">
          <Label>Room prefix (empty: the only or first room)</Label>
          <Input value={room} onChange={(e) => setRoom(e.target.value)} />
        </div>
        <div className="space-y-1">
          <Label>Its add-on options as JSON (optional)</Label>
          <textarea
            value={options}
            onChange={(e) => setOptions(e.target.value)}
            rows={3}
            className="w-full rounded-md border border-input bg-background px-2.5 py-1.5 text-xs font-mono"
          />
        </div>
        <label className="flex items-center justify-between rounded-lg border p-2.5 text-xs">
          <span>Replace the room if it was imported before</span>
          <Switch checked={replace} onCheckedChange={setReplace} aria-label="Replace the room" />
        </label>
        {missing > 0 && (
          <label className="flex items-center justify-between rounded-lg border p-2.5 text-xs">
            <span>
              Save it with {missing} {missing === 1 ? "thing" : "things"} missing (the room stays switched off)
            </span>
            <Switch checked={incomplete} onCheckedChange={setIncomplete} aria-label="Save an incomplete room" />
          </label>
        )}
        <div className="flex gap-2">
          <Button size="sm" variant="outline" disabled={busy} onClick={() => run(false)}>
            Preview
          </Button>
          <Button size="sm" disabled={busy || report === null || (missing > 0 && !incomplete)}
            onClick={() => run(true)}>
            Import
          </Button>
        </div>
        {report && (
          <pre className="max-h-72 overflow-auto rounded-lg bg-muted/60 p-3 text-[11px] font-mono whitespace-pre-wrap">
            {report}
          </pre>
        )}
      </CardContent>
    </Card>
  );
}
