import { demoApi } from "./demo-client";
import type {
  AiAdvisoryReport,
  AiAskAnswer,
  AiCycleReport,
  AiDecision,
  AiPowers,
  AlertRecord,
  AlertRule,
  AppSettings,
  CatchTestResult,
  ChangeLogEntry,
  ClimateControlConfig,
  ControlMode,
  DecisionRecord,
  DosingPump,
  ErrorCodeInfo,
  GrowPlan,
  GrowRun,
  HaClimateDiscoveryReport,
  HaEntity,
  HardwareMapping,
  ManualClimateCommand,
  OverviewResponse,
  PlannedIntent,
  RawPoint,
  Room,
  RunoffResponse,
  ServerStatus,
  ShotEvent,
  SpotCheckRecord,
  StrainRecipe,
  SubstrateProfile,
  TimerProgram,
  TwinResult,
  TwoPointCalibration,
  Zone,
  ZoneAnalyticsRow,
  ZoneDetailResponse,
  ZoneHealthRadar,
  ZoneParams,
} from "./types";

/** A build or link that has no server at all: everything on screen is made up in the browser. */
const staticDemoMode =
  import.meta.env.VITE_STATIC_DEMO === "1" ||
  (typeof window !== "undefined" && window.location.hostname.endsWith(".github.io"));

/** Until a server has said it is the demo, nothing may be drawn that was not measured. */
let serverIsDemo = false;

export function isStaticDemo(): boolean {
  return staticDemoMode;
}

/** True only where made-up readings are expected: the static demo and a server run with --demo. */
export function isDemoData(): boolean {
  return staticDemoMode || serverIsDemo;
}

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly code?: string,
  ) {
    super(message);
  }
}

/** Relative to the page, so it also works under Home Assistant's ingress path. */
function address(path: string): string {
  return new URL(`.${path}`, document.baseURI).toString();
}

export function socketAddress(): string {
  return address("/api/ws").replace(/^http/, "ws");
}

async function req<T>(
  path: string,
  demo: () => Promise<T>,
  init?: RequestInit,
): Promise<T> {
  if (staticDemoMode) return demo();
  let res: Response;
  try {
    res = await fetch(address(path), {
      headers: { "Content-Type": "application/json" },
      ...init,
    });
  } catch {
    throw new ApiError("The controller does not answer", 0, "offline");
  }
  const json = (res.headers.get("content-type") ?? "").includes("application/json");
  const data = json ? await res.json().catch(() => null) : null;
  if (!res.ok) {
    throw new ApiError(data?.error || `Request failed (${res.status})`, res.status, data?.code);
  }
  if (data === null) throw new ApiError("The controller gave an unreadable answer", res.status);
  return data as T;
}

const noServer = (): Promise<never> =>
  Promise.reject(new ApiError("Not part of the browser demo", 0));

/** What a person sets on a dosing pump. The server keeps the rest. */
export type DosingPumpSetupBody = Omit<
  DosingPump,
  "id" | "room_id" | "prime_active" | "last_dose_at" | "calibrated_ml_per_s"
> & { calibrated_ml_per_s: number | null };

export const api = {
  overview: async () => {
    const data = await req<OverviewResponse>("/api/overview", () => demoApi.overview());
    serverIsDemo = data.demo_mode;
    return data;
  },

  status: () => req<ServerStatus>("/api/status", noServer),

  login: (token: string) =>
    req<{ ok: boolean }>("/api/login", noServer, {
      method: "POST",
      body: JSON.stringify({ token }),
    }),

  setControlMode: (
    roomId: string,
    body: {
      mode: ControlMode;
      confirm?: string;
      other_controller_is_off?: boolean;
      accept_missing?: boolean;
    },
  ) =>
    req<{ room: Room; day_not_read?: string[] }>(`/api/rooms/${roomId}/control-mode`, noServer, {
      method: "POST",
      body: JSON.stringify(body),
    }),

  decisions: (roomId: string, hours = 24, limit = 100) =>
    req<{ decisions: DecisionRecord[] }>(
      `/api/rooms/${roomId}/decisions?events=true&hours=${hours}&limit=${limit}`,
      () => Promise.resolve({ decisions: [] }),
    ),

  runoff: (roomId: string) =>
    req<RunoffResponse>(`/api/rooms/${roomId}/runoff`, () =>
      Promise.resolve({ sump_power_entity: null, sump: null }),
    ),

  comparePython: (roomId: string, hours = 24) =>
    req<{ report: string }>(`/api/rooms/${roomId}/compare?hours=${hours}`, noServer),

  importPython: (body: {
    room?: string;
    options?: unknown;
    write?: boolean;
    replace?: boolean;
    incomplete?: boolean;
  }) =>
    req<{ room_id: string; saved: boolean; report: string; missing: string[] }>("/api/import/python", noServer, {
      method: "POST",
      body: JSON.stringify(body),
    }),

  sensorHistory: (roomId: string, sensor: string, hours: number) =>
    req<{ entity_id: string | null; points: RawPoint[] }>(
      `/api/rooms/${roomId}/history?sensor=${sensor}&hours=${Math.min(744, Math.max(1, Math.ceil(hours)))}`,
      () => Promise.resolve({ entity_id: null, points: [] }),
    ),

  createRoom: (body: {
    name: string;
    substrate: SubstrateProfile;
    zones: number;
    lights_on_hour?: number;
    lights_off_hour?: number;
  }) =>
    req<{ room: Room; zones_created: number }>(
      "/api/rooms",
      () => demoApi.createRoom(body),
      { method: "POST", body: JSON.stringify(body) },
    ),

  /** In `hardware`, an entity left out stays as it is and null takes it off. */
  patchRoom: (
    roomId: string,
    body: Partial<Omit<Room, "hardware">> & { hardware?: Partial<HardwareMapping> },
  ) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}`,
      () => demoApi.patchRoom(roomId, body),
      { method: "PATCH", body: JSON.stringify(body) },
    ),

  stopRoom: (roomId: string) =>
    req<{ room: Room; stopped: boolean }>(
      `/api/rooms/${roomId}/stop`,
      () => demoApi.stopRoom(roomId),
      { method: "POST" },
    ),

  clearFault: (roomId: string) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}/clear-fault`,
      () => demoApi.clearFault(roomId),
      { method: "POST" },
    ),

  roomAnalytics: (roomId: string) =>
    req<{ room_id: string; zones: ZoneAnalyticsRow[] }>(
      `/api/rooms/${roomId}/analytics`,
      () => demoApi.roomAnalytics(roomId),
    ),

  roomRadar: (roomId: string) =>
    req<{
      room_id: string;
      room_health_score: number;
      zones: ZoneHealthRadar[];
    }>(`/api/rooms/${roomId}/radar`, () => demoApi.roomRadar(roomId)),

  simulateZone: (roomId: string, zoneId: number, proposed: ZoneParams) =>
    req<{
      room_id: string;
      zone_id: number;
      zone_name: string;
      result: TwinResult;
    }>(
      `/api/rooms/${roomId}/zones/${zoneId}/simulate`,
      () => demoApi.simulateZone(roomId, zoneId, proposed),
      { method: "POST", body: JSON.stringify(proposed) },
    ),

  listSpotChecks: (roomId: string) =>
    req<{ spot_checks: SpotCheckRecord[] }>(
      `/api/rooms/${roomId}/spot-checks`,
      () => demoApi.listSpotChecks(roomId),
    ),

  recordSpotCheck: (
    roomId: string,
    zoneId: number,
    body: {
      runoff_ph?: number | null;
      runoff_ec?: number | null;
      runoff_pct?: number | null;
      note?: string;
    },
  ) =>
    req<{ spot_check: SpotCheckRecord }>(
      `/api/rooms/${roomId}/zones/${zoneId}/spot-checks`,
      () => demoApi.recordSpotCheck(roomId, zoneId, body),
      { method: "POST", body: JSON.stringify(body) },
    ),

  runCatchTest: (
    roomId: string,
    zoneId: number,
    body: { measured_ml: number; duration_s: number; apply_to_zone?: boolean },
  ) =>
    req<{ result: CatchTestResult; applied: boolean; zone: Zone }>(
      `/api/rooms/${roomId}/zones/${zoneId}/catch-test`,
      () => demoApi.runCatchTest(roomId, zoneId, body),
      { method: "POST", body: JSON.stringify(body) },
    ),

  setGoldenRun: (runId: string) =>
    req<{ run: GrowRun }>(
      `/api/runs/${runId}/golden`,
      () => demoApi.setGoldenRun(runId),
      { method: "POST" },
    ),

  // ---- Strain Recipe Library ----
  listRecipes: () =>
    req<{ recipes: StrainRecipe[] }>("/api/recipes", () =>
      demoApi.listRecipes(),
    ),

  saveRecipe: (recipe: StrainRecipe) =>
    req<{ recipe: StrainRecipe }>(
      recipe.id ? `/api/recipes/${recipe.id}` : "/api/recipes",
      () => demoApi.saveRecipe(recipe),
      { method: recipe.id ? "PUT" : "POST", body: JSON.stringify(recipe) },
    ),

  deleteRecipe: (recipeId: string) =>
    req<{ deleted: boolean }>(
      `/api/recipes/${recipeId}`,
      () => demoApi.deleteRecipe(recipeId),
      { method: "DELETE" },
    ),

  applyRecipeToRoom: (
    recipeId: string,
    roomId: string,
    enableClimateFollow = true,
  ) =>
    req<{ room: Room; plan: GrowPlan; zones_updated: number }>(
      `/api/recipes/${recipeId}/apply`,
      () => demoApi.applyRecipeToRoom(recipeId, roomId, enableClimateFollow),
      {
        method: "POST",
        body: JSON.stringify({
          room_id: roomId,
          enable_climate_follow: enableClimateFollow,
        }),
      },
    ),

  // ---- Room Climate Control & HA Auto-Discovery ----
  patchRoomClimate: (
    roomId: string,
    body: { climate?: ClimateControlConfig; hardware?: Partial<HardwareMapping> },
  ) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}/climate`,
      () => demoApi.patchRoomClimate(roomId, body),
      { method: "PATCH", body: JSON.stringify(body) },
    ),

  sendClimateCommand: (roomId: string, cmd: ManualClimateCommand) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}/climate/command`,
      () => demoApi.sendClimateCommand(roomId, cmd),
      { method: "POST", body: JSON.stringify(cmd) },
    ),

  discoverHaClimate: (roomId: string, roomHint?: string, apply = false) =>
    req<{
      report: HaClimateDiscoveryReport;
      applied: boolean;
      room: Room;
    }>(
      `/api/rooms/${roomId}/ha/discover-climate`,
      () => demoApi.discoverHaClimate(roomId, roomHint, apply),
      {
        method: "POST",
        body: JSON.stringify({ room_hint: roomHint, apply }),
      },
    ),

  aiAdvise: (roomId: string) =>
    req<{ report: AiAdvisoryReport }>(
      `/api/rooms/${roomId}/ai-advise`,
      () => demoApi.aiAdvise(roomId),
      { method: "POST" },
    ),

  aiDecisions: (roomId?: string, limit = 50) => {
    const qs = new URLSearchParams({ limit: String(limit) });
    if (roomId) qs.set("room_id", roomId);
    return req<{ decisions: AiDecision[] }>(`/api/ai/decisions?${qs}`, () =>
      demoApi.aiDecisions(roomId, limit),
    );
  },

  aiRunCycle: (roomId: string) =>
    req<{ cycle: AiCycleReport }>(
      `/api/rooms/${roomId}/ai/run`,
      () => demoApi.aiRunCycle(roomId),
      { method: "POST" },
    ),

  patchAiPowers: (roomId: string, powers: AiPowers) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}/ai/powers`,
      () => demoApi.patchAiPowers(roomId, powers),
      { method: "PATCH", body: JSON.stringify(powers) },
    ),

  aiAsk: (roomId: string, question: string) =>
    req<{ answer: AiAskAnswer }>(
      `/api/rooms/${roomId}/ai/ask`,
      () => demoApi.aiAsk(roomId, question),
      { method: "POST", body: JSON.stringify({ question }) },
    ),

  aiResume: (roomId: string) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}/ai/resume`,
      () => demoApi.aiResume(roomId),
      { method: "POST" },
    ),

  calibrateFeed: (
    roomId: string,
    body: {
      probe: "ph" | "ec";
      low_reference: number;
      low_measured: number;
      high_reference: number;
      high_measured: number;
    },
  ) =>
    req<{ calibration: TwoPointCalibration; saved: boolean }>(
      `/api/rooms/${roomId}/calibrate/feed`,
      () => demoApi.calibrateFeed(roomId, body),
      { method: "POST", body: JSON.stringify(body) },
    ),

  createDosingPump: (roomId: string, body: DosingPumpSetupBody) =>
    req<{ pump: DosingPump }>(`/api/rooms/${roomId}/dosing`, noServer, {
      method: "POST",
      body: JSON.stringify(body),
    }),

  updateDosingPump: (roomId: string, pumpId: string, body: DosingPumpSetupBody) =>
    req<{ pump: DosingPump }>(`/api/rooms/${roomId}/dosing/${pumpId}`, noServer, {
      method: "PUT",
      body: JSON.stringify(body),
    }),

  removeDosingPump: (roomId: string, pumpId: string) =>
    req<{ ok: boolean }>(`/api/rooms/${roomId}/dosing/${pumpId}`, noServer, { method: "DELETE" }),

  calibratePump: (
    roomId: string,
    pumpId: string,
    measured_ml: number,
    run_seconds: number,
  ) =>
    req<{ pump: DosingPump; calibrated_ml_per_s: number }>(
      `/api/rooms/${roomId}/dosing/${pumpId}/calibrate`,
      () => demoApi.calibratePump(roomId, pumpId, measured_ml, run_seconds),
      { method: "POST", body: JSON.stringify({ measured_ml, run_seconds }) },
    ),

  zoneDetail: (roomId: string, zoneId: number, hours = 24) =>
    req<ZoneDetailResponse>(
      `/api/rooms/${roomId}/zones/${zoneId}?hours=${Math.min(168, Math.ceil(hours))}`,
      () => demoApi.zoneDetail(roomId, zoneId),
    ),

  patchZoneParams: (roomId: string, zoneId: number, params: ZoneParams) =>
    req<{ zone: Zone; warnings: string[] }>(
      `/api/rooms/${roomId}/zones/${zoneId}/params`,
      () => demoApi.patchZoneParams(roomId, zoneId, params),
      { method: "PATCH", body: JSON.stringify(params) },
    ),

  patchZoneControls: (
    roomId: string,
    zoneId: number,
    body: Partial<
      Pick<
        Zone,
        | "name"
        | "enabled"
        | "manual_override"
        | "irrigation_mode"
        | "plant_count"
        | "substrate_l_per_plant"
        | "drippers_per_plant"
        | "dripper_flow_lph"
        | "valve_entity"
        | "flush_valve_entity"
      >
    >,
  ) =>
    req<{ zone: Zone }>(
      `/api/rooms/${roomId}/zones/${zoneId}/controls`,
      () => demoApi.patchZoneControls(roomId, zoneId, body),
      { method: "PATCH", body: JSON.stringify(body) },
    ),

  runTestShot: (roomId: string, zoneId: number, duration_s: number) =>
    req<{ shot: ShotEvent }>(
      `/api/rooms/${roomId}/zones/${zoneId}/test-shot`,
      () => demoApi.runTestShot(roomId, zoneId, duration_s),
      { method: "POST", body: JSON.stringify({ duration_s }) },
    ),

  upsertTimer: (roomId: string, program: TimerProgram) =>
    req<{ timer: TimerProgram }>(
      `/api/rooms/${roomId}/timers`,
      () => demoApi.upsertTimer(roomId, program),
      { method: "POST", body: JSON.stringify(program) },
    ),

  deleteTimer: (roomId: string, timerId: string) =>
    req<{ deleted: boolean }>(
      `/api/rooms/${roomId}/timers/${timerId}`,
      () => demoApi.deleteTimer(roomId, timerId),
      { method: "DELETE" },
    ),

  projectedTimers: (roomId: string) =>
    req<{ intents: PlannedIntent[] }>(
      `/api/rooms/${roomId}/timers/projected`,
      () => demoApi.projectedTimers(roomId),
    ),

  savePlan: (roomId: string, plan: GrowPlan) =>
    req<{ plan: GrowPlan }>(
      `/api/rooms/${roomId}/plan`,
      () => demoApi.savePlan(roomId, plan),
      { method: "PUT", body: JSON.stringify(plan) },
    ),

  applyPlanStage: (roomId: string, stage_name: string) =>
    req<{ room: Room; zones_updated: number }>(
      `/api/rooms/${roomId}/plan/apply-stage`,
      () => demoApi.applyPlanStage(roomId, stage_name),
      { method: "POST", body: JSON.stringify({ stage_name }) },
    ),

  runDose: (
    roomId: string,
    pumpId: string,
    dose_ml: number,
    bench_calibration = false,
  ) =>
    req<{ room: Room; dosed_ml: number }>(
      `/api/rooms/${roomId}/dosing/${pumpId}/dose`,
      () => demoApi.runDose(roomId, pumpId, dose_ml, bench_calibration),
      { method: "POST", body: JSON.stringify({ dose_ml, bench_calibration }) },
    ),

  runManifoldSequence: (
    roomId: string,
    body: {
      action:
        | "batch_refill"
        | "recirculate"
        | "flush_mainline"
        | "flush_table"
        | "drain_waste"
        | "all_off";
      zone_id?: number;
      duration_s?: number;
      skip_fill?: boolean;
    },
  ) =>
    req<{ room: Room; action: string }>(
      `/api/rooms/${roomId}/manifold/sequence`,
      () => demoApi.runManifoldSequence(roomId, body),
      { method: "POST", body: JSON.stringify(body) },
    ),

  toggleSolenoid: (
    roomId: string,
    body: { solenoid: string; on: boolean; zone_id?: number },
  ) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}/manifold/solenoid`,
      () => demoApi.toggleSolenoid(roomId, body),
      { method: "POST", body: JSON.stringify(body) },
    ),

  setPumpPrime: (
    roomId: string,
    body: { pump_id?: string; active: boolean },
  ) =>
    req<{ ok: boolean }>(
      `/api/rooms/${roomId}/dosing/prime`,
      () => demoApi.setPumpPrime(roomId, body),
      { method: "POST", body: JSON.stringify(body) },
    ),

  setSumpLeak: (roomId: string, leaking: boolean) =>
    req<{ room: Room }>(
      `/api/rooms/${roomId}/manifold/leak`,
      () => demoApi.setSumpLeak(roomId, leaking),
      { method: "POST", body: JSON.stringify({ leaking }) },
    ),

  listShots: (roomId?: string, limit = 100) => {
    const qs = new URLSearchParams({ limit: String(limit) });
    if (roomId) qs.set("room_id", roomId);
    return req<{ shots: ShotEvent[] }>(`/api/shots?${qs}`, () =>
      demoApi.listShots(roomId, limit),
    );
  },

  listRuns: (roomId?: string) => {
    const qs = roomId ? `?room_id=${encodeURIComponent(roomId)}` : "";
    return req<{ runs: GrowRun[] }>(`/api/runs${qs}`, () =>
      demoApi.listRuns(roomId),
    );
  },

  saveRun: (body: {
    room_id: string;
    name: string;
    cultivar: string;
    notes?: string;
  }) =>
    req<{ run: GrowRun }>("/api/runs", () => demoApi.saveRun(body), {
      method: "POST",
      body: JSON.stringify(body),
    }),

  listAlerts: (onlyActive = false) =>
    req<{ alerts: AlertRecord[] }>(
      `/api/alerts?only_active=${onlyActive}`,
      () => demoApi.listAlerts(onlyActive),
    ),

  dismissAlert: (alertId: string) =>
    req<{ dismissed: boolean }>(
      `/api/alerts/${alertId}/dismiss`,
      () => demoApi.dismissAlert(alertId),
      { method: "POST" },
    ),

  listAlertRules: () =>
    req<{ rules: AlertRule[] }>("/api/alert-rules", () =>
      demoApi.listAlertRules(),
    ),

  upsertAlertRule: (rule: AlertRule) =>
    req<{ rule: AlertRule }>(
      "/api/alert-rules",
      () => demoApi.upsertAlertRule(rule),
      { method: "POST", body: JSON.stringify(rule) },
    ),

  deleteAlertRule: (ruleId: string) =>
    req<{ deleted: boolean }>(
      `/api/alert-rules/${ruleId}`,
      () => demoApi.deleteAlertRule(ruleId),
      { method: "DELETE" },
    ),

  errorCodes: () =>
    req<{ codes: ErrorCodeInfo[] }>("/api/error-codes", () =>
      demoApi.errorCodes(),
    ),

  listChanges: () =>
    req<{ changes: ChangeLogEntry[] }>("/api/changes", () =>
      demoApi.listChanges(),
    ),

  revertChange: (changeId: string) =>
    req<{ change: ChangeLogEntry }>(
      `/api/changes/${changeId}/revert`,
      () => demoApi.revertChange(changeId),
      { method: "POST" },
    ),

  getSettings: () =>
    req<{ settings: AppSettings }>("/api/settings", () =>
      demoApi.getSettings(),
    ),

  saveSettings: (
    body: Partial<AppSettings> & { ha_token?: string; ai_api_key?: string },
  ) =>
    req<{ settings: AppSettings; restart_required?: boolean }>(
      "/api/settings",
      () => demoApi.saveSettings(body),
      { method: "PUT", body: JSON.stringify(body) },
    ),

  searchHaEntities: (q: string, domain?: string) => {
    const qs = new URLSearchParams({ q });
    if (domain) qs.set("domain", domain);
    return req<{ entities: HaEntity[] }>(`/api/ha/entities?${qs}`, () =>
      demoApi.searchHaEntities(q),
    );
  },

  testHaConnection: (ha_url: string, ha_token?: string) =>
    req<{ connected: boolean; problem?: string | null }>(
      "/api/ha/test",
      () => demoApi.testHaConnection(),
      { method: "POST", body: JSON.stringify({ ha_url, ha_token }) },
    ),

  watchdogBlueprint: () =>
    req<{ filename: string; yaml: string }>("/api/ha/blueprint", () =>
      demoApi.watchdogBlueprint(),
    ),

  demoStep: (minutes = 30) =>
    req<{ stepped_minutes: number }>(
      "/api/demo/step",
      () => demoApi.demoStep(minutes),
      { method: "POST", body: JSON.stringify({ minutes }) },
    ),

  demoToggleLights: (roomId: string) =>
    req<{ lights_on: boolean }>(
      `/api/demo/toggle-lights/${roomId}`,
      () => demoApi.demoToggleLights(roomId),
      { method: "POST" },
    ),

  demoReset: () =>
    req<{ reset: boolean }>("/api/demo/reset", () => demoApi.demoReset(), {
      method: "POST",
    }),
};
