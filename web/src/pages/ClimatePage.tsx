import * as React from "react";
import {
  AirVent,
  CloudRain,
  Fan,
  Flame,
  Gauge,
  Leaf,
  Lightbulb,
  Save,
  ScanSearch,
  ShieldCheck,
  Snowflake,
  Sun,
  Thermometer,
  Wind,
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
import {
  InspectorTrendChart,
  MetricInspector,
  RangeBandGraphic,
  TAPPABLE_CARD_CLS,
  TapHint,
} from "@/components/ui/metric-inspector";
import { Progress, TabsList } from "@/components/ui/progress";
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import { calcVpd } from "@/lib/athena-recipes";
import { LIVE_MAPPING_NOTE, changedOnly } from "@/lib/utils";
import type {
  ClimateControlConfig,
  HardwareMapping,
  ManualClimateCommand,
  OverviewResponse,
  StrainRecipe,
} from "@/lib/types";

interface ClimatePageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

const DEFAULT_CLIMATE: ClimateControlConfig = {
  enabled: false,
  follow_recipe_id: null,
  target_temp_c: 26.5,
  target_rh_pct: 62,
  target_vpd_kpa: 1.3,
  target_co2_ppm: 1300,
  target_ppfd: 1000,
  target_air_velocity_ms: 0.6,
  leaf_temp_offset_c: -1.4,
  max_fixture_ppfd: 1200,
  ac_kp: 18,
  ac_ki: 1.2,
  ac_kd: 4,
  temp_deadband_c: 0.5,
  rh_deadband_pct: 2.5,
  co2_deadband_ppm: 50,
  min_ac_cycle_min: 5,
  co2_exhaust_interlock: true,
  max_co2_safety_ppm: 1800,
  high_temp_dim_c: 31.5,
  high_temp_cutoff_c: 34.5,
  exhaust_min_pct: 10,
  exhaust_max_pct: 100,
  intake_ratio: 0.85,
  night_vent_enabled: true,
};

/** The mapped sensor behind each card, whose history Home Assistant keeps. */
const SENSOR_FIELDS: Record<string, string> = {
  "Air Temp": "air_temp_entity",
  "Leaf Temp": "leaf_temp_entity",
  "Root Zone Temp": "root_temp_entity",
  "Humidity (RH)": "humidity_entity",
  "Air VPD": "vpd_entity",
  "Leaf VPD": "leaf_vpd_entity",
  "CO₂ Level": "co2_entity",
  "Canopy PPFD": "ppfd_entity",
  "Air Velocity": "air_velocity_entity",
};

export function ClimatePage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: ClimatePageProps) {
  const bundle =
    overview.rooms.find((b) => b.room.id === selectedRoomId) ??
    overview.rooms[0];

  const [tab, setTab] = React.useState("controls");
  const [recipes, setRecipes] = React.useState<StrainRecipe[]>([]);
  const [climateDraft, setClimateDraft] = React.useState<ClimateControlConfig>(
    bundle?.room.climate ? structuredClone(bundle.room.climate) : DEFAULT_CLIMATE,
  );
  const [hwDraft, setHwDraft] = React.useState<HardwareMapping>(
    bundle?.room.hardware ? structuredClone(bundle.room.hardware) : ({} as HardwareMapping),
  );
  const [saving, setSaving] = React.useState(false);
  const [discovering, setDiscovering] = React.useState(false);
  const [activeSensor, setActiveSensor] = React.useState<string | null>(null);

  React.useEffect(() => {
    api
      .listRecipes()
      .then((r) => setRecipes(r.recipes))
      .catch(() => setRecipes([]));
  }, []);

  React.useEffect(() => {
    if (!bundle) return;
    setClimateDraft(
      bundle.room.climate ? structuredClone(bundle.room.climate) : DEFAULT_CLIMATE,
    );
    setHwDraft(structuredClone(bundle.room.hardware));
  }, [bundle?.room.id, bundle?.room.last_heartbeat]);

  if (!bundle) return null;
  const { room } = bundle;
  const env = room.env;

  async function saveClimate(nextClimate = climateDraft, nextHw = hwDraft) {
    setSaving(true);
    try {
      await api.patchRoomClimate(room.id, {
        climate: nextClimate,
        hardware: changedOnly(room.hardware, nextHw),
      });
      onNotify(`Saved climate configuration & HA mappings for ${room.name}`);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to save climate config");
    } finally {
      setSaving(false);
    }
  }

  async function sendCmd(cmd: ManualClimateCommand, label: string) {
    try {
      await api.sendClimateCommand(room.id, cmd);
      onNotify(`${room.name}: ${label}`);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Climate command failed");
    }
  }

  async function runHaDiscover(apply: boolean) {
    setDiscovering(true);
    try {
      const res = await api.discoverHaClimate(room.id, room.name, apply);
      setHwDraft(res.report.suggested);
      onNotify(
        apply
          ? `Auto-mapped ${res.report.matched_count} Home Assistant environmental entities for ${room.name}`
          : `Found ${res.report.matched_count} matching HA entities (scanned ${res.report.scanned_count}) — click Save Mappings to apply`,
      );
      if (apply) onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "HA discovery failed");
    } finally {
      setDiscovering(false);
    }
  }

  const linkedRecipe = recipes.find((r) => r.id === climateDraft.follow_recipe_id);
  const pidPct = env.ac_pid_output_pct ?? 0;

  const sensorCards = [
    {
      label: "Air Temp",
      value: env.air_temp_c != null ? `${env.air_temp_c.toFixed(1)}°C` : "—",
      sub: `Target ${climateDraft.target_temp_c.toFixed(1)}°C`,
      icon: Thermometer,
      accent: "text-red-400",
    },
    {
      label: "Leaf Temp",
      value: env.leaf_temp_c != null ? `${env.leaf_temp_c.toFixed(1)}°C` : "—",
      sub:
        env.air_temp_c != null && env.leaf_temp_c != null
          ? `Δ ${(env.leaf_temp_c - env.air_temp_c).toFixed(1)}°C vs air`
          : `Offset ${climateDraft.leaf_temp_offset_c}°C`,
      icon: Leaf,
      accent: "text-emerald-400",
    },
    {
      label: "Root Zone Temp",
      value: env.root_temp_c != null ? `${env.root_temp_c.toFixed(1)}°C` : "—",
      sub: "Ideal 19–22°C",
      icon: Thermometer,
      accent: "text-sky-400",
    },
    {
      label: "Humidity (RH)",
      value: env.humidity_pct != null ? `${env.humidity_pct.toFixed(1)}%` : "—",
      sub: `Target ${climateDraft.target_rh_pct.toFixed(0)}% · Dew ${env.dew_point_c?.toFixed(1) ?? "—"}°C`,
      icon: CloudRain,
      accent: "text-cyan-400",
    },
    {
      label: "Air VPD",
      value: env.vpd_kpa != null ? `${env.vpd_kpa.toFixed(2)} kPa` : "—",
      sub: `Target ${climateDraft.target_vpd_kpa.toFixed(2)} kPa`,
      icon: Gauge,
      accent: "text-emerald-500",
    },
    {
      label: "Leaf VPD",
      value: env.leaf_vpd_kpa != null ? `${env.leaf_vpd_kpa.toFixed(2)} kPa` : "—",
      sub: "True stomatal pull",
      icon: Leaf,
      accent: "text-teal-400",
    },
    {
      label: "CO₂ Level",
      value: env.co2_ppm != null ? `${Math.round(env.co2_ppm)} ppm` : "—",
      sub: `Target ${Math.round(climateDraft.target_co2_ppm)} ppm`,
      icon: Wind,
      accent: "text-indigo-400",
    },
    {
      label: "Canopy PPFD",
      value: env.ppfd_umol != null ? `${Math.round(env.ppfd_umol)} µmol` : "—",
      sub: `Dimmer ${hwDraft.light_dimmer_entity ? (env.light_dimmer_pct ?? "—") : "—"}% · Target ${Math.round(climateDraft.target_ppfd)}`,
      icon: Sun,
      accent: "text-amber-400",
    },
    {
      label: "Daily Light (DLI)",
      value: env.dli_mol != null ? `${env.dli_mol.toFixed(1)} mol` : "—",
      sub: `${room.lights_on_hour}:00 – ${room.lights_off_hour}:00 (${env.lights_on ? "ON" : "OFF"})`,
      icon: Lightbulb,
      accent: "text-yellow-400",
    },
    {
      label: "Air Velocity",
      value: env.air_velocity_ms != null ? `${env.air_velocity_ms.toFixed(2)} m/s` : "—",
      sub: `Circ Fans ${hwDraft.circ_fan_entity ? (env.circ_fan_pct ?? "—") : "—"}% · Target ${climateDraft.target_air_velocity_ms} m/s`,
      icon: Fan,
      accent: "text-sky-300",
    },
  ];

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <Snowflake className="h-5 w-5 text-primary" />
            Climate & Environmental Control · {room.name}
          </h1>
          <p className="text-sm text-muted-foreground">
            Full Home Assistant environmental sensors & closed-loop control for AC PID, dehumidifiers, CO₂ injection, room venting, and canopy dimming.
          </p>
        </div>

        <TabsList
          value={tab}
          onChange={setTab}
          items={[
            { value: "controls", label: "Live Controls & PID" },
            { value: "tuning", label: "PID & Interlocks" },
            { value: "ha", label: "HA Entities & Discover" },
          ]}
        />
      </div>

      {/* Master Climate Auto-Control & Recipe Follow Strip */}
      <Card>
        <CardContent className="p-4 flex flex-wrap items-center justify-between gap-4">
          <div className="flex items-center gap-3">
            <Switch
              checked={climateDraft.enabled}
              onCheckedChange={(v) => {
                const next = { ...climateDraft, enabled: v };
                setClimateDraft(next);
                saveClimate(next, hwDraft);
              }}
              aria-label="Enable Closed-Loop Climate Control"
            />
            <div>
              <div className="flex items-center gap-2">
                <p className="text-sm font-semibold">
                  Closed-Loop Climate Control:{" "}
                  {climateDraft.enabled ? "ACTIVE" : "MONITOR ONLY"}
                </p>
                {linkedRecipe && (
                  <Badge variant="info">
                    Following {linkedRecipe.strain} (Day {room.grow_day})
                  </Badge>
                )}
              </div>
              <p className="text-xs text-muted-foreground">
                {(climateDraft.last_decision_reasons ?? []).join(" · ") ||
                  "Toggle ON to drive mapped Home Assistant AC, dehumidifiers, CO₂, venting, and lights."}
              </p>
            </div>
          </div>

          <div className="flex items-center gap-2">
            <Label className="text-xs text-muted-foreground whitespace-nowrap">
              Hourly Recipe:
            </Label>
            <select
              value={climateDraft.follow_recipe_id ?? ""}
              onChange={(e) => {
                const next = {
                  ...climateDraft,
                  follow_recipe_id: e.target.value || null,
                };
                setClimateDraft(next);
                saveClimate(next, hwDraft);
              }}
              className="h-8 rounded-md border border-input bg-background px-2.5 text-xs font-medium"
            >
              <option value="">Manual Targets</option>
              {recipes.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.strain} ({r.athena_line})
                </option>
              ))}
            </select>
          </div>
        </CardContent>
      </Card>

      {/* 10 Environmental Sensor Cards (2-up mobile, 5-up desktop — every card tappable!) */}
      <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-5 gap-2.5 sm:gap-3">
        {sensorCards.map((sc) => {
          const Icon = sc.icon;
          return (
            <Card
              key={sc.label}
              role="button"
              tabIndex={0}
              onClick={() => setActiveSensor(sc.label)}
              onKeyDown={(e) => e.key === "Enter" && setActiveSensor(sc.label)}
              className={`group ${TAPPABLE_CARD_CLS}`}
            >
              <CardContent className="p-3 sm:p-3.5 space-y-1">
                <div className="flex items-center justify-between text-xs text-muted-foreground">
                  <span className="truncate">{sc.label}</span>
                  <div className="flex items-center gap-1 shrink-0">
                    <Icon className={`h-3.5 w-3.5 ${sc.accent}`} />
                    <TapHint />
                  </div>
                </div>
                <p className="text-lg sm:text-xl font-semibold tabular-nums">
                  {sc.value}
                </p>
                <p className="text-[11px] text-muted-foreground truncate tabular-nums">
                  {sc.sub}
                </p>
              </CardContent>
            </Card>
          );
        })}
      </div>

      {/* TAB 1: LIVE ACTUATOR CONTROLS */}
      {tab === "controls" && (
        <div className="grid gap-4 lg:grid-cols-2">
          {/* AC / HVAC + PID */}
          <Card>
            <CardHeader className="pb-3">
              <div className="flex items-center justify-between">
                <div>
                  <CardTitle className="text-base flex items-center gap-2">
                    <Snowflake className="h-4 w-4 text-sky-400" />
                    AC / HVAC PID Controller
                  </CardTitle>
                  <CardDescription className="font-mono text-[11px]">
                    {hwDraft.ac_climate_entity ?? "Unmapped climate.* entity"}
                  </CardDescription>
                </div>
                <Badge
                  variant={
                    env.ac_mode === "cool"
                      ? "info"
                      : env.ac_mode === "heat"
                        ? "warning"
                        : "secondary"
                  }
                  className="uppercase"
                >
                  {env.ac_mode ?? "off"} · {env.ac_setpoint_c?.toFixed(1) ?? "—"}°C
                </Badge>
              </div>
            </CardHeader>
            <CardContent className="space-y-4">
              <div className="space-y-1.5">
                <div className="flex justify-between text-xs tabular-nums">
                  <span className="text-muted-foreground">PID Demand Output</span>
                  <strong>
                    {pidPct >= 0 ? `+${pidPct.toFixed(0)}% Cooling` : `${pidPct.toFixed(0)}% Heating`}
                  </strong>
                </div>
                <Progress value={Math.min(100, Math.abs(pidPct))} />
              </div>

              <div className="grid grid-cols-4 gap-1.5">
                {(["cool", "heat", "fan_only", "off"] as const).map((m) => (
                  <Button
                    key={m}
                    size="sm"
                    variant={env.ac_mode === m ? "default" : "outline"}
                    className="text-xs capitalize"
                    onClick={() => sendCmd({ ac_mode: m }, `AC set to ${m.toUpperCase()}`)}
                  >
                    {m === "cool" && <Snowflake className="h-3 w-3" />}
                    {m === "heat" && <Flame className="h-3 w-3" />}
                    {m.replace("_", " ")}
                  </Button>
                ))}
              </div>

              <div className="flex items-center gap-2">
                <Label className="text-xs whitespace-nowrap">AC Setpoint (°C)</Label>
                <Input
                  type="number"
                  step={0.5}
                  value={climateDraft.target_temp_c}
                  onChange={(e) =>
                    setClimateDraft({ ...climateDraft, target_temp_c: Number(e.target.value) })
                  }
                  className="h-8 w-24 tabular-nums"
                />
                <Button
                  size="sm"
                  variant="secondary"
                  className="h-8 text-xs"
                  onClick={() =>
                    sendCmd(
                      { ac_setpoint_c: climateDraft.target_temp_c },
                      `AC setpoint → ${climateDraft.target_temp_c.toFixed(1)}°C`,
                    )
                  }
                >
                  Send to HA
                </Button>
              </div>
            </CardContent>
          </Card>

          {/* Dehumidifiers & Humidifier */}
          <Card>
            <CardHeader className="pb-3">
              <div className="flex items-center justify-between">
                <div>
                  <CardTitle className="text-base flex items-center gap-2">
                    <CloudRain className="h-4 w-4 text-cyan-400" />
                    Dehumidifiers & Humidifier Staging
                  </CardTitle>
                  <CardDescription>
                    Mutually exclusive RH/VPD staging — Stage 2 kicks in at +4% RH above deadband.
                  </CardDescription>
                </div>
                <Badge variant="outline" className="tabular-nums">
                  Target {climateDraft.target_rh_pct}% RH
                </Badge>
              </div>
            </CardHeader>
            <CardContent className="space-y-3">
              <div className="grid gap-2 sm:grid-cols-3">
                <div className="flex items-center justify-between rounded-lg border p-3">
                  <div>
                    <p className="text-xs font-semibold">Dehu Stage 1</p>
                    <p className="text-[10px] font-mono text-muted-foreground truncate max-w-28">
                      {hwDraft.dehumidifier_1_entity ?? "unmapped"}
                    </p>
                  </div>
                  <Switch
                    checked={Boolean(env.dehu_1_on)}
                    onCheckedChange={(v) =>
                      sendCmd({ dehu_1_on: v }, `Dehumidifier 1 ${v ? "ON" : "OFF"}`)
                    }
                  />
                </div>
                <div className="flex items-center justify-between rounded-lg border p-3">
                  <div>
                    <p className="text-xs font-semibold">Dehu Stage 2</p>
                    <p className="text-[10px] font-mono text-muted-foreground truncate max-w-28">
                      {hwDraft.dehumidifier_2_entity ?? "unmapped"}
                    </p>
                  </div>
                  <Switch
                    checked={Boolean(env.dehu_2_on)}
                    onCheckedChange={(v) =>
                      sendCmd({ dehu_2_on: v }, `Dehumidifier 2 ${v ? "ON" : "OFF"}`)
                    }
                  />
                </div>
                <div className="flex items-center justify-between rounded-lg border p-3">
                  <div>
                    <p className="text-xs font-semibold">Humidifier</p>
                    <p className="text-[10px] font-mono text-muted-foreground truncate max-w-28">
                      {hwDraft.humidifier_entity ?? "unmapped"}
                    </p>
                  </div>
                  <Switch
                    checked={Boolean(env.humidifier_on)}
                    onCheckedChange={(v) =>
                      sendCmd({ humidifier_on: v }, `Humidifier ${v ? "ON" : "OFF"}`)
                    }
                  />
                </div>
              </div>
            </CardContent>
          </Card>

          {/* CO2 Injection & Exhaust Safety Interlock */}
          <Card>
            <CardHeader className="pb-3">
              <div className="flex items-center justify-between">
                <div>
                  <CardTitle className="text-base flex items-center gap-2">
                    <Wind className="h-4 w-4 text-indigo-400" />
                    CO₂ Injection & Safety Interlocks
                  </CardTitle>
                  <CardDescription className="font-mono text-[11px]">
                    {hwDraft.co2_valve_entity ?? "Unmapped CO2 solenoid"}
                  </CardDescription>
                </div>
                <Badge variant={env.co2_injecting ? "success" : "secondary"}>
                  {env.co2_injecting ? "INJECTING" : "IDLE"}
                </Badge>
              </div>
            </CardHeader>
            <CardContent className="space-y-3">
              <div className="flex flex-wrap gap-1.5 text-xs">
                <Badge variant={env.lights_on ? "success" : "warning"}>
                  <ShieldCheck className="h-3 w-3" /> Lights {env.lights_on ? "ON" : "OFF (CO₂ Locked)"}
                </Badge>
                <Badge
                  variant={(env.exhaust_fan_pct ?? 0) < 25 ? "success" : "warning"}
                >
                  Exhaust Interlock: {(env.exhaust_fan_pct ?? 0) < 25 ? "Clear" : "Held"}
                </Badge>
                <Badge variant="outline">
                  Hard Ceiling: {climateDraft.max_co2_safety_ppm} ppm
                </Badge>
                <Badge variant={env.ceiling_vent_on ? "warning" : "secondary"}>
                  Ceiling Vent: {env.ceiling_vent_on ? "PURGING" : "Closed"}
                </Badge>
                <Badge variant={env.co2_tank_empty_warn ? "destructive" : "outline"}>
                  {env.co2_tank_empty_warn
                    ? "CO₂ Tank Low / Empty"
                    : `Relay Cutoff: ${climateDraft.co2_max_run_min ?? 5}m`}
                </Badge>
                {env.mold_risk_pct != null && (
                  <Badge
                    variant={
                      env.mold_risk_pct >= 60
                        ? "destructive"
                        : env.mold_risk_pct >= 35
                          ? "warning"
                          : "success"
                    }
                  >
                    Mold Risk: {env.mold_risk_pct.toFixed(0)}%
                  </Badge>
                )}
              </div>

              <div className="flex items-center justify-between rounded-lg border p-3">
                <div>
                  <p className="text-xs font-semibold">Low-CO₂ Auto-Dim Canopy Lights</p>
                  <p className="text-[11px] text-muted-foreground">
                    Dims LEDs to {climateDraft.low_co2_dim_pct ?? 65}% if CO₂ drops below{" "}
                    {climateDraft.low_co2_threshold_ppm ?? 600} ppm under lights.
                  </p>
                </div>
                <Switch
                  checked={Boolean(climateDraft.low_co2_dim_enabled ?? true)}
                  onCheckedChange={async (v) => {
                    const next = { ...climateDraft, low_co2_dim_enabled: v };
                    setClimateDraft(next);
                    await api.patchRoomClimate(room.id, { climate: next });
                    onNotify(`Low-CO₂ auto-dim ${v ? "enabled" : "disabled"}`);
                    onRefresh();
                  }}
                />
              </div>

              <div className="flex items-center justify-between rounded-lg border p-3">
                <div>
                  <p className="text-xs font-semibold">Manual CO₂ Solenoid Override</p>
                  <p className="text-[11px] text-muted-foreground">
                    Refuses to open if room CO₂ ≥ {climateDraft.max_co2_safety_ppm} ppm.
                  </p>
                </div>
                <Switch
                  checked={Boolean(env.co2_injecting)}
                  onCheckedChange={(v) =>
                    sendCmd({ co2_injecting: v }, `CO₂ solenoid ${v ? "OPENED" : "CLOSED"}`)
                  }
                />
              </div>
            </CardContent>
          </Card>

          {/* Room Venting (Exhaust, Intake & Canopy Fans) + Canopy Dimmer */}
          <Card>
            <CardHeader className="pb-3">
              <CardTitle className="text-base flex items-center gap-2">
                <AirVent className="h-4 w-4 text-sky-400" />
                Room Venting, Canopy Fans & LED Dimmer
              </CardTitle>
              <CardDescription>
                Negative-pressure exhaust/intake control plus thermal-protected canopy dimming.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-3.5 text-xs tabular-nums">
              <div className="space-y-1">
                <div className="flex justify-between">
                  <span>Exhaust Vent Fan ({hwDraft.exhaust_fan_entity ?? "unmapped"})</span>
                  <strong>{hwDraft.exhaust_fan_entity ? `${env.exhaust_fan_pct ?? "—"}%` : "—"}</strong>
                </div>
                <input
                  type="range"
                  min={0}
                  max={100}
                  step={5}
                  value={env.exhaust_fan_pct ?? 0}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    sendCmd(
                      {
                        exhaust_fan_pct: v,
                        intake_fan_pct: Math.round(v * climateDraft.intake_ratio),
                      },
                      `Exhaust vent → ${v}%`,
                    );
                  }}
                  className="w-full accent-primary cursor-pointer"
                />
              </div>

              <div className="space-y-1">
                <div className="flex justify-between">
                  <span>Canopy Circulation Fans ({hwDraft.circ_fan_entity ?? "unmapped"})</span>
                  <strong>{hwDraft.circ_fan_entity ? `${env.circ_fan_pct ?? "—"}%` : "—"}</strong>
                </div>
                <input
                  type="range"
                  min={0}
                  max={100}
                  step={5}
                  value={env.circ_fan_pct ?? 0}
                  onChange={(e) =>
                    sendCmd(
                      { circ_fan_pct: Number(e.target.value) },
                      `Canopy fans → ${e.target.value}%`,
                    )
                  }
                  className="w-full accent-primary cursor-pointer"
                />
              </div>

              <div className="space-y-1">
                <div className="flex justify-between items-center">
                  <span>Canopy LED Dimmer ({hwDraft.light_dimmer_entity ?? hwDraft.lights_entity ?? "unmapped"})</span>
                  <div className="flex items-center gap-2">
                    <strong>{hwDraft.light_dimmer_entity ? (env.light_dimmer_pct ?? "—") : "—"}% ({env.ppfd_umol != null ? Math.round(env.ppfd_umol) : "—"} µmol)</strong>
                    <Switch
                      checked={env.lights_on}
                      onCheckedChange={(v) =>
                        sendCmd({ lights_on: v }, `Canopy lights ${v ? "ON" : "OFF"}`)
                      }
                    />
                  </div>
                </div>
                <input
                  type="range"
                  min={0}
                  max={100}
                  step={5}
                  value={env.light_dimmer_pct ?? 0}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    sendCmd(
                      { lights_on: v > 0, light_dimmer_pct: v },
                      `LED dimmer → ${v}%`,
                    );
                  }}
                  className="w-full accent-amber-500 cursor-pointer"
                />
              </div>

              {/* 21-Day Light Acclimation Ramp (lights step up over the first weeks) */}
              <div className="flex items-center justify-between gap-3 rounded-lg border bg-muted/25 p-2.5">
                <div className="min-w-0">
                  <p className="text-xs font-semibold">
                    Light Acclimation Ramp ({climateDraft.acclimation_start_pct ?? 50}% →{" "}
                    {climateDraft.acclimation_end_pct ?? 90}% · {climateDraft.acclimation_days ?? 21}d)
                  </p>
                  <p className="text-[11px] text-muted-foreground">
                    Linear daily brightness ramp from flip/transplant (Day {room.grow_day} cap:{" "}
                    {Math.min(
                      climateDraft.acclimation_end_pct ?? 90,
                      Math.round(
                        (climateDraft.acclimation_start_pct ?? 50) +
                          ((climateDraft.acclimation_end_pct ?? 90) -
                            (climateDraft.acclimation_start_pct ?? 50)) *
                            Math.min(
                              1,
                              Math.max(0, room.grow_day - 1) /
                                Math.max(1, (climateDraft.acclimation_days ?? 21) - 1),
                            ),
                      ),
                    )}
                    %).
                  </p>
                </div>
                <Switch
                  checked={Boolean(climateDraft.acclimation_enabled)}
                  onCheckedChange={async (v) => {
                    const next = { ...climateDraft, acclimation_enabled: v };
                    setClimateDraft(next);
                    await api.patchRoomClimate(room.id, { climate: next });
                    onNotify(`Light acclimation ramp ${v ? "enabled" : "disabled"}`);
                    onRefresh();
                  }}
                />
              </div>
            </CardContent>
          </Card>
        </div>
      )}

      {/* TAB 2: PID GAINS, DEADBANDS & SAFETY INTERLOCKS */}
      {tab === "tuning" && (
        <Card>
          <CardHeader>
            <CardTitle className="text-base">
              AC PID Tuning, Deadbands & Hardware Safety Interlocks
            </CardTitle>
            <CardDescription>
              Configure proportional/integral/derivative gains, thermal dimming cutoffs, and CO₂ exhaust safety rules.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="grid grid-cols-2 sm:grid-cols-4 gap-3 text-xs">
              {(
                [
                  ["target_temp_c", "Manual Temp Target (°C)", 0.2],
                  ["target_rh_pct", "Manual RH Target (%)", 1],
                  ["target_co2_ppm", "Manual CO₂ Target (ppm)", 50],
                  ["target_ppfd", "Manual PPFD Target", 25],
                  ["max_fixture_ppfd", "Max Fixture PPFD (100%)", 25],
                  ["leaf_temp_offset_c", "Fallback Leaf Offset (°C)", 0.1],
                  ["target_air_velocity_ms", "Target Air Velocity (m/s)", 0.05],
                  ["temp_deadband_c", "Temp Deadband (±°C)", 0.1],
                  ["ac_kp", "AC PID Kp", 1],
                  ["ac_ki", "AC PID Ki", 0.1],
                  ["ac_kd", "AC PID Kd", 0.5],
                  ["rh_deadband_pct", "RH Deadband (±%)", 0.5],
                  ["max_co2_safety_ppm", "CO₂ Safety Ceiling (ppm)", 50],
                  ["high_temp_dim_c", "Thermal Dim Temp (°C)", 0.5],
                  ["high_temp_cutoff_c", "Thermal Cutoff Temp (°C)", 0.5],
                  ["intake_ratio", "Intake / Exhaust Ratio", 0.05],
                ] as [keyof ClimateControlConfig, string, number][]
              ).map(([key, label, step]) => (
                <div key={key} className="space-y-1">
                  <Label className="text-[11px]">{label}</Label>
                  <Input
                    type="number"
                    step={step}
                    value={Number(climateDraft[key] ?? 0)}
                    onChange={(e) =>
                      setClimateDraft({ ...climateDraft, [key]: Number(e.target.value) })
                    }
                    className="h-8 tabular-nums"
                  />
                </div>
              ))}
            </div>

            <div className="grid sm:grid-cols-2 gap-3 pt-2">
              <div className="flex items-center justify-between rounded-lg border p-3">
                <div>
                  <p className="text-xs font-semibold">CO₂ ↔ Exhaust Interlock</p>
                  <p className="text-[11px] text-muted-foreground">
                    Automatically holds CO₂ solenoid shut whenever exhaust fan ≥ 25%.
                  </p>
                </div>
                <Switch
                  checked={climateDraft.co2_exhaust_interlock}
                  onCheckedChange={(v) =>
                    setClimateDraft({ ...climateDraft, co2_exhaust_interlock: v })
                  }
                />
              </div>
              <div className="flex items-center justify-between rounded-lg border p-3">
                <div>
                  <p className="text-xs font-semibold">Night Air-Exchange Venting</p>
                  <p className="text-[11px] text-muted-foreground">
                    Maintains minimum 20% exhaust during lights-off to prevent night RH spikes.
                  </p>
                </div>
                <Switch
                  checked={climateDraft.night_vent_enabled}
                  onCheckedChange={(v) =>
                    setClimateDraft({ ...climateDraft, night_vent_enabled: v })
                  }
                />
              </div>
            </div>

            <div className="flex justify-end">
              <Button onClick={() => saveClimate()} disabled={saving}>
                <Save className="h-4 w-4" /> Save PID & Safety Settings
              </Button>
            </div>
          </CardContent>
        </Card>
      )}

      {/* TAB 3: HOME ASSISTANT ENTITY MAPPINGS & 1-CLICK AUTO-DISCOVERY */}
      {tab === "ha" && (
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <CardTitle className="text-base">
                  Home Assistant Environmental Entities · {room.name}
                </CardTitle>
                <CardDescription>
                  Map your HA sensors (`sensor.*`) and controls (`climate.*`, `humidifier.*`, `fan.*`, `light.*`, `switch.*`) or auto-discover them in 1 click.
                </CardDescription>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant="outline"
                  disabled={discovering}
                  onClick={() => runHaDiscover(false)}
                >
                  <ScanSearch className="h-4 w-4" /> Scan HA
                </Button>
                <Button
                  size="sm"
                  disabled={discovering}
                  onClick={() => runHaDiscover(true)}
                >
                  <ScanSearch className="h-4 w-4" /> Auto-Discover & Apply
                </Button>
              </div>
            </div>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="grid sm:grid-cols-2 lg:grid-cols-3 gap-3 text-xs">
              {(
                [
                  ["air_temp_entity", "Air Temp Sensor (sensor.*)"],
                  ["leaf_temp_entity", "Leaf IR Temp Sensor (sensor.*)"],
                  ["root_temp_entity", "Root Zone Temp Sensor (sensor.*)"],
                  ["humidity_entity", "Humidity RH Sensor (sensor.*)"],
                  ["vpd_entity", "Air VPD Sensor (optional)"],
                  ["leaf_vpd_entity", "Leaf VPD Sensor (optional)"],
                  ["dew_point_entity", "Dew Point Sensor (optional)"],
                  ["co2_entity", "CO₂ Sensor (sensor.*)"],
                  ["ppfd_entity", "PPFD / PAR Sensor (sensor.*)"],
                  ["dli_entity", "DLI Sensor (optional)"],
                  ["air_velocity_entity", "Air Velocity Sensor (sensor.*)"],
                  ["ac_climate_entity", "AC / HVAC Control (climate.*)"],
                  ["heater_entity", "Aux Heater (climate.* / switch.*)"],
                  ["dehumidifier_1_entity", "Dehumidifier 1 (humidifier.* / switch.*)"],
                  ["dehumidifier_2_entity", "Dehumidifier 2 (humidifier.* / switch.*)"],
                  ["humidifier_entity", "Humidifier / Fogger (humidifier.* / switch.*)"],
                  ["co2_valve_entity", "CO₂ Solenoid / Regulator (switch.* / valve.*)"],
                  ["exhaust_fan_entity", "Exhaust Vent Fan (fan.* / number.*)"],
                  ["intake_fan_entity", "Intake Fan (fan.* / number.*)"],
                  ["circ_fan_entity", "Canopy Circulation Fans (fan.* / switch.*)"],
                  ["light_dimmer_entity", "Canopy Light / Dimmer (light.* / number.*)"],
                ] as [keyof HardwareMapping, string][]
              ).map(([key, label]) => (
                <div key={key} className="space-y-1">
                  <Label className="text-[11px]">{label}</Label>
                  <Input
                    value={String(hwDraft[key] ?? "")}
                    placeholder="e.g. climate.flower_ac"
                    onChange={(e) =>
                      setHwDraft({
                        ...hwDraft,
                        [key]: e.target.value.trim() || null,
                      })
                    }
                    className="h-8 font-mono text-xs"
                  />
                </div>
              ))}
            </div>

            <div className="flex items-center justify-end gap-3">
              {room.control_mode === "live" && (
                <span className="text-xs text-muted-foreground">{LIVE_MAPPING_NOTE}</span>
              )}
              <Button onClick={() => saveClimate()} disabled={saving}>
                <Save className="h-4 w-4" /> Save HA Entity Mappings
              </Button>
            </div>
          </CardContent>
        </Card>
      )}

      {/* In-Situ Climate Sensor Inspector (tappable from all 10 sensor cards) */}
      {(() => {
        if (!activeSensor) return null;
        const meta: Record<
          string,
          {
            live: string;
            unit: string;
            value: number | null | undefined;
            dMin: number;
            dMax: number;
            bMin: number;
            bMax: number;
            target?: number;
            color: string;
            amp: number;
            seed: number;
            decimals: number;
            tip: string;
          }
        > = {
          "Air Temp": {
            live: env.air_temp_c != null ? `${env.air_temp_c.toFixed(1)}°C` : "—",
            unit: "°C",
            value: env.air_temp_c,
            dMin: 15,
            dMax: 35,
            bMin: climateDraft.target_temp_c - climateDraft.temp_deadband_c,
            bMax: climateDraft.target_temp_c + climateDraft.temp_deadband_c,
            target: climateDraft.target_temp_c,
            color: "#ef4444",
            amp: 1.8,
            seed: 1,
            decimals: 1,
            tip: "Athena runs 27–28°C with elevated CO₂ in Stretch/Bulk, stepping down to 21.5–23°C in Ripen to preserve monoterpenes.",
          },
          "Leaf Temp": {
            live: env.leaf_temp_c != null ? `${env.leaf_temp_c.toFixed(1)}°C` : "—",
            unit: "°C",
            value: env.leaf_temp_c,
            dMin: 15,
            dMax: 34,
            bMin: 21,
            bMax: 27,
            target: Number((climateDraft.target_temp_c + climateDraft.leaf_temp_offset_c).toFixed(1)),
            color: "#10b981",
            amp: 1.6,
            seed: 2,
            decimals: 1,
            tip: "Healthy transpiring LED canopies run 1.0–2.0°C cooler than air temp. If leaf temp rises above air temp, suspect stomatal closure or root stress.",
          },
          "Root Zone Temp": {
            live: env.root_temp_c != null ? `${env.root_temp_c.toFixed(1)}°C` : "—",
            unit: "°C",
            value: env.root_temp_c,
            dMin: 14,
            dMax: 28,
            bMin: 19,
            bMax: 22.5,
            target: 21,
            color: "#38bdf8",
            amp: 0.9,
            seed: 3,
            decimals: 1,
            tip: "19–22°C maximizes dissolved oxygen in Rockwool/Coco pore water while suppressing Pythium and root rot pathogens.",
          },
          "Humidity (RH)": {
            live: env.humidity_pct != null ? `${env.humidity_pct.toFixed(1)}%` : "—",
            unit: "%",
            value: env.humidity_pct,
            dMin: 30,
            dMax: 85,
            bMin: climateDraft.target_rh_pct - climateDraft.rh_deadband_pct,
            bMax: climateDraft.target_rh_pct + climateDraft.rh_deadband_pct,
            target: climateDraft.target_rh_pct,
            color: "#06b6d4",
            amp: 4.5,
            seed: 4,
            decimals: 1,
            tip: `Current dew point is ${env.dew_point_c?.toFixed(1) ?? "—"}°C. Keep leaf temp at least 3°C above dew point during lights-off to prevent Botrytis condensation.`,
          },
          "Air VPD": {
            live: env.vpd_kpa != null ? `${env.vpd_kpa.toFixed(2)} kPa` : "—",
            unit: " kPa",
            value: env.vpd_kpa,
            dMin: 0.4,
            dMax: 2.0,
            bMin: 1.0,
            bMax: 1.5,
            target: climateDraft.target_vpd_kpa,
            color: "#10b981",
            amp: 0.18,
            seed: 5,
            decimals: 2,
            tip: "Target 0.8–1.1 kPa in Veg, 1.2–1.5 kPa in Generative Stretch & Finish, and 1.0–1.3 kPa during peak Vegetative Bulk.",
          },
          "Leaf VPD": {
            live: env.leaf_vpd_kpa != null ? `${env.leaf_vpd_kpa.toFixed(2)} kPa` : "—",
            unit: " kPa",
            value: env.leaf_vpd_kpa,
            dMin: 0.3,
            dMax: 1.8,
            bMin: 0.85,
            bMax: 1.35,
            target: 1.05,
            color: "#14b8a6",
            amp: 0.16,
            seed: 6,
            decimals: 2,
            tip: "Leaf VPD uses SVP(T_leaf) − AVP(T_air, RH), measuring the true vapor pressure gradient pulling water through plant stomata.",
          },
          "CO₂ Level": {
            live: env.co2_ppm != null ? `${Math.round(env.co2_ppm)} ppm` : "—",
            unit: " ppm",
            value: env.co2_ppm,
            dMin: 350,
            dMax: 1850,
            bMin: Math.max(400, climateDraft.target_co2_ppm - climateDraft.co2_deadband_ppm),
            bMax: climateDraft.target_co2_ppm + climateDraft.co2_deadband_ppm,
            target: climateDraft.target_co2_ppm,
            color: "#6366f1",
            amp: 140,
            seed: 7,
            decimals: 0,
            tip: "CO₂ enrichment (1200–1450 ppm) unlocks high-PPFD photosynthesis (950–1150 µmol). Safety interlocks lock the solenoid OFF during dark hours and exhaust purges.",
          },
          "Canopy PPFD": {
            live: env.ppfd_umol != null ? `${Math.round(env.ppfd_umol)} µmol` : "—",
            unit: " µmol",
            value: env.ppfd_umol,
            dMin: 0,
            dMax: climateDraft.max_fixture_ppfd,
            bMin: Math.max(0, climateDraft.target_ppfd - 100),
            bMax: Math.min(climateDraft.max_fixture_ppfd, climateDraft.target_ppfd + 100),
            target: climateDraft.target_ppfd,
            color: "#f59e0b",
            amp: 120,
            seed: 8,
            decimals: 0,
            tip: "High-temp thermal dimming automatically pulls fixture output to ≤60% if air temp crosses your thermal dim threshold.",
          },
          "Daily Light (DLI)": {
            live: env.dli_mol != null ? `${env.dli_mol.toFixed(1)} mol` : "—",
            unit: " mol",
            value: env.dli_mol,
            dMin: 0,
            dMax: 60,
            bMin: 35,
            bMax: 48,
            target: 43,
            color: "#eab308",
            amp: 3.5,
            seed: 9,
            decimals: 1,
            tip: "DLI (mol/m²/day) = PPFD × photoperiod hours × 0.0036. Peak flower targets 40–48 mol/m²/d with supplemented CO₂.",
          },
          "Air Velocity": {
            live: env.air_velocity_ms != null ? `${env.air_velocity_ms.toFixed(2)} m/s` : "—",
            unit: " m/s",
            value: env.air_velocity_ms,
            dMin: 0,
            dMax: 1.5,
            bMin: 0.35,
            bMax: 0.85,
            target: climateDraft.target_air_velocity_ms,
            color: "#38bdf8",
            amp: 0.08,
            seed: 10,
            decimals: 2,
            tip: "0.4–0.8 m/s across the canopy breaks the leaf boundary layer for CO₂ exchange and eliminates humid microclimates without causing wind burn.",
          },
        };
        const m = meta[activeSensor];
        if (!m) return null;

        return (
          <MetricInspector
            open={true}
            onOpenChange={(o) => !o && setActiveSensor(null)}
            title={`${activeSensor} · ${room.name}`}
            subtitle="Interactive timeline graph (1h → 1m + custom), optimal band & in-situ controls"
            liveValue={m.live}
            tooltip={m.tip}
            footer={
              <Button size="sm" disabled={saving} onClick={() => saveClimate()}>
                <Save className="h-3.5 w-3.5" /> Save Targets
              </Button>
            }
          >
            <RangeBandGraphic
              value={m.value}
              domainMin={m.dMin}
              domainMax={m.dMax}
              bandMin={m.bMin}
              bandMax={m.bMax}
              target={m.target}
              unit={m.unit}
            />
            <InspectorTrendChart
              key={activeSensor}
              title={`${activeSensor} History`}
              source={
                SENSOR_FIELDS[activeSensor]
                  ? { roomId: room.id, sensor: SENSOR_FIELDS[activeSensor] }
                  : undefined
              }
              seriesSpec={{
                current: m.value ?? null,
                amplitude: m.amp,
                seedOffset: m.seed,
                minClamp: m.dMin,
                maxClamp: m.dMax,
                decimals: m.decimals,
                mode: activeSensor === "Canopy PPFD" ? "ppfd" : "diurnal",
                lightsOnHour: room.lights_on_hour,
                lightsOffHour: room.lights_off_hour,
              }}
              unit={m.unit}
              color={m.color}
              bandMin={m.bMin}
              bandMax={m.bMax}
              target={m.target}
              domain={[m.dMin, m.dMax]}
            />

            {/* Contextual In-Situ Configuration Controls */}
            <div className="space-y-3 pt-2 border-t text-xs">
              {(activeSensor === "Air Temp" || activeSensor === "Air VPD" || activeSensor === "Leaf VPD") && (
                <div className="grid grid-cols-2 gap-3">
                  <div className="space-y-1">
                    <Label className="text-[11px]">Target Air Temp (°C)</Label>
                    <Input
                      type="number"
                      step={0.2}
                      value={climateDraft.target_temp_c}
                      onChange={(e) => {
                        const t = Number(e.target.value);
                        setClimateDraft({
                          ...climateDraft,
                          target_temp_c: t,
                          target_vpd_kpa: calcVpd(t, climateDraft.target_rh_pct),
                        });
                      }}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label className="text-[11px]">Target RH (%) → VPD {calcVpd(climateDraft.target_temp_c, climateDraft.target_rh_pct)} kPa</Label>
                    <Input
                      type="number"
                      step={1}
                      value={climateDraft.target_rh_pct}
                      onChange={(e) => {
                        const rh = Number(e.target.value);
                        setClimateDraft({
                          ...climateDraft,
                          target_rh_pct: rh,
                          target_vpd_kpa: calcVpd(climateDraft.target_temp_c, rh),
                        });
                      }}
                    />
                  </div>
                </div>
              )}

              {activeSensor === "Air Temp" && (
                <div className="grid grid-cols-4 gap-1.5">
                  {(["cool", "heat", "fan_only", "off"] as const).map((mode) => (
                    <Button
                      key={mode}
                      size="sm"
                      variant={env.ac_mode === mode ? "default" : "outline"}
                      className="text-xs capitalize"
                      onClick={() => sendCmd({ ac_mode: mode, ac_setpoint_c: climateDraft.target_temp_c }, `AC → ${mode}`)}
                    >
                      {mode.replace("_", " ")}
                    </Button>
                  ))}
                </div>
              )}

              {activeSensor === "Leaf Temp" && (
                <div className="space-y-1">
                  <Label className="text-[11px]">Fallback Leaf-to-Air Offset (°C when IR unmapped)</Label>
                  <Input
                    type="number"
                    step={0.1}
                    value={climateDraft.leaf_temp_offset_c}
                    onChange={(e) =>
                      setClimateDraft({ ...climateDraft, leaf_temp_offset_c: Number(e.target.value) })
                    }
                  />
                </div>
              )}

              {activeSensor === "Humidity (RH)" && (
                <div className="space-y-3">
                  <div className="grid grid-cols-2 gap-3">
                    <div className="space-y-1">
                      <Label className="text-[11px]">Target RH (%)</Label>
                      <Input
                        type="number"
                        step={1}
                        value={climateDraft.target_rh_pct}
                        onChange={(e) =>
                          setClimateDraft({ ...climateDraft, target_rh_pct: Number(e.target.value) })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-[11px]">RH Deadband (±%)</Label>
                      <Input
                        type="number"
                        step={0.5}
                        value={climateDraft.rh_deadband_pct}
                        onChange={(e) =>
                          setClimateDraft({ ...climateDraft, rh_deadband_pct: Number(e.target.value) })
                        }
                      />
                    </div>
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <Button
                      size="sm"
                      variant={env.dehu_1_on ? "default" : "outline"}
                      onClick={() => sendCmd({ dehu_1_on: !env.dehu_1_on }, `Dehu 1 ${!env.dehu_1_on ? "ON" : "OFF"}`)}
                    >
                      Dehu 1: {env.dehu_1_on ? "ON" : "OFF"}
                    </Button>
                    <Button
                      size="sm"
                      variant={env.dehu_2_on ? "default" : "outline"}
                      onClick={() => sendCmd({ dehu_2_on: !env.dehu_2_on }, `Dehu 2 ${!env.dehu_2_on ? "ON" : "OFF"}`)}
                    >
                      Dehu 2: {env.dehu_2_on ? "ON" : "OFF"}
                    </Button>
                    <Button
                      size="sm"
                      variant={env.humidifier_on ? "default" : "outline"}
                      onClick={() => sendCmd({ humidifier_on: !env.humidifier_on }, `Humidifier ${!env.humidifier_on ? "ON" : "OFF"}`)}
                    >
                      Humidifier: {env.humidifier_on ? "ON" : "OFF"}
                    </Button>
                  </div>
                </div>
              )}

              {activeSensor === "CO₂ Level" && (
                <div className="space-y-3">
                  <div className="grid grid-cols-2 gap-3">
                    <div className="space-y-1">
                      <Label className="text-[11px]">Target CO₂ (ppm)</Label>
                      <Input
                        type="number"
                        step={50}
                        value={climateDraft.target_co2_ppm}
                        onChange={(e) =>
                          setClimateDraft({ ...climateDraft, target_co2_ppm: Number(e.target.value) })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-[11px]">Hard Safety Ceiling (ppm)</Label>
                      <Input
                        type="number"
                        step={50}
                        value={climateDraft.max_co2_safety_ppm}
                        onChange={(e) =>
                          setClimateDraft({ ...climateDraft, max_co2_safety_ppm: Number(e.target.value) })
                        }
                      />
                    </div>
                  </div>
                  <div className="flex items-center justify-between rounded-lg border p-2.5">
                    <span>Manual CO₂ Solenoid</span>
                    <Switch
                      checked={Boolean(env.co2_injecting)}
                      onCheckedChange={(v) => sendCmd({ co2_injecting: v }, `CO₂ solenoid ${v ? "ON" : "OFF"}`)}
                    />
                  </div>
                </div>
              )}

              {(activeSensor === "Canopy PPFD" || activeSensor === "Daily Light (DLI)") && (
                <div className="space-y-3">
                  <div className="space-y-1">
                    <div className="flex justify-between">
                      <span>Live Canopy LED Dimmer</span>
                      <strong>{env.light_dimmer_pct ?? 0}%</strong>
                    </div>
                    <input
                      type="range"
                      min={0}
                      max={100}
                      step={5}
                      value={env.light_dimmer_pct ?? 0}
                      onChange={(e) => {
                        const v = Number(e.target.value);
                        sendCmd({ lights_on: v > 0, light_dimmer_pct: v }, `LED Dimmer → ${v}%`);
                      }}
                      className="w-full accent-amber-500 cursor-pointer"
                    />
                  </div>
                  <div className="grid grid-cols-2 gap-3">
                    <div className="space-y-1">
                      <Label className="text-[11px]">Target PPFD (µmol)</Label>
                      <Input
                        type="number"
                        step={25}
                        value={climateDraft.target_ppfd}
                        onChange={(e) =>
                          setClimateDraft({ ...climateDraft, target_ppfd: Number(e.target.value) })
                        }
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-[11px]">Thermal Dim Temp (°C)</Label>
                      <Input
                        type="number"
                        step={0.5}
                        value={climateDraft.high_temp_dim_c}
                        onChange={(e) =>
                          setClimateDraft({ ...climateDraft, high_temp_dim_c: Number(e.target.value) })
                        }
                      />
                    </div>
                  </div>
                </div>
              )}

              {activeSensor === "Air Velocity" && (
                <div className="space-y-3">
                  <div className="space-y-1">
                    <div className="flex justify-between">
                      <span>Live Canopy Circulation Fans</span>
                      <strong>{hwDraft.circ_fan_entity ? `${env.circ_fan_pct ?? "—"}%` : "—"}</strong>
                    </div>
                    <input
                      type="range"
                      min={0}
                      max={100}
                      step={5}
                      value={env.circ_fan_pct ?? 0}
                      onChange={(e) =>
                        sendCmd({ circ_fan_pct: Number(e.target.value) }, `Canopy fans → ${e.target.value}%`)
                      }
                      className="w-full accent-primary cursor-pointer"
                    />
                  </div>
                  <div className="space-y-1">
                    <Label className="text-[11px]">Target Air Velocity (m/s)</Label>
                    <Input
                      type="number"
                      step={0.05}
                      value={climateDraft.target_air_velocity_ms}
                      onChange={(e) =>
                        setClimateDraft({
                          ...climateDraft,
                          target_air_velocity_ms: Number(e.target.value),
                        })
                      }
                    />
                  </div>
                </div>
              )}
            </div>
          </MetricInspector>
        );
      })()}
    </div>
  );
}
