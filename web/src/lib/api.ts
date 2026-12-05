import type {
  AiAdvisoryReport,
  AlertRecord,
  AlertRule,
  AppSettings,
  ChangeLogEntry,
  DosingPump,
  ErrorCodeInfo,
  GrowPlan,
  GrowRun,
  HaEntity,
  OverviewResponse,
  PlannedIntent,
  Room,
  ShotEvent,
  SubstrateProfile,
  TimerProgram,
  TwoPointCalibration,
  Zone,
  ZoneAnalyticsRow,
  ZoneDetailResponse,
  ZoneParams,
} from "./types";

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    headers: { "Content-Type": "application/json", ...(init?.headers ?? {}) },
    ...init,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    throw new Error(data.error || `Request failed (${res.status})`);
  }
  return data as T;
}

export const api = {
  overview: () => req<OverviewResponse>("/api/overview"),

  createRoom: (body: {
    name: string;
    substrate: SubstrateProfile;
    zones: number;
    lights_on_hour?: number;
    lights_off_hour?: number;
  }) =>
    req<{ room: Room; zones_created: number }>("/api/rooms", {
      method: "POST",
      body: JSON.stringify(body),
    }),

  patchRoom: (roomId: string, body: Partial<Room>) =>
    req<{ room: Room }>(`/api/rooms/${roomId}`, {
      method: "PATCH",
      body: JSON.stringify(body),
    }),

  stopRoom: (roomId: string) =>
    req<{ room: Room; stopped: boolean }>(`/api/rooms/${roomId}/stop`, {
      method: "POST",
    }),

  clearFault: (roomId: string) =>
    req<{ room: Room }>(`/api/rooms/${roomId}/clear-fault`, {
      method: "POST",
    }),

  roomAnalytics: (roomId: string) =>
    req<{ room_id: string; zones: ZoneAnalyticsRow[] }>(
      `/api/rooms/${roomId}/analytics`,
    ),

  aiAdvise: (roomId: string) =>
    req<{ report: AiAdvisoryReport }>(`/api/rooms/${roomId}/ai-advise`, {
      method: "POST",
    }),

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
      { method: "POST", body: JSON.stringify(body) },
    ),

  calibratePump: (
    roomId: string,
    pumpId: string,
    measured_ml: number,
    run_seconds: number,
  ) =>
    req<{ pump: DosingPump; calibrated_ml_per_s: number }>(
      `/api/rooms/${roomId}/dosing/${pumpId}/calibrate`,
      { method: "POST", body: JSON.stringify({ measured_ml, run_seconds }) },
    ),

  zoneDetail: (roomId: string, zoneId: number, hours = 24) =>
    req<ZoneDetailResponse>(
      `/api/rooms/${roomId}/zones/${zoneId}?hours=${hours}`,
    ),

  patchZoneParams: (roomId: string, zoneId: number, params: ZoneParams) =>
    req<{ zone: Zone; warnings: string[] }>(
      `/api/rooms/${roomId}/zones/${zoneId}/params`,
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
      >
    >,
  ) =>
    req<{ zone: Zone }>(`/api/rooms/${roomId}/zones/${zoneId}/controls`, {
      method: "PATCH",
      body: JSON.stringify(body),
    }),

  runTestShot: (roomId: string, zoneId: number, duration_s: number) =>
    req<{ shot: ShotEvent }>(
      `/api/rooms/${roomId}/zones/${zoneId}/test-shot`,
      { method: "POST", body: JSON.stringify({ duration_s }) },
    ),

  upsertTimer: (roomId: string, program: TimerProgram) =>
    req<{ timer: TimerProgram }>(`/api/rooms/${roomId}/timers`, {
      method: "POST",
      body: JSON.stringify(program),
    }),

  deleteTimer: (roomId: string, timerId: string) =>
    req<{ deleted: boolean }>(`/api/rooms/${roomId}/timers/${timerId}`, {
      method: "DELETE",
    }),

  projectedTimers: (roomId: string) =>
    req<{ intents: PlannedIntent[] }>(`/api/rooms/${roomId}/timers/projected`),

  savePlan: (roomId: string, plan: GrowPlan) =>
    req<{ plan: GrowPlan }>(`/api/rooms/${roomId}/plan`, {
      method: "PUT",
      body: JSON.stringify(plan),
    }),

  applyPlanStage: (roomId: string, stage_name: string) =>
    req<{ room: Room; zones_updated: number }>(
      `/api/rooms/${roomId}/plan/apply-stage`,
      { method: "POST", body: JSON.stringify({ stage_name }) },
    ),

  runDose: (roomId: string, pumpId: string, dose_ml: number) =>
    req<{ room: Room; dosed_ml: number }>(
      `/api/rooms/${roomId}/dosing/${pumpId}/dose`,
      { method: "POST", body: JSON.stringify({ dose_ml }) },
    ),

  listShots: (roomId?: string, limit = 100) => {
    const qs = new URLSearchParams({ limit: String(limit) });
    if (roomId) qs.set("room_id", roomId);
    return req<{ shots: ShotEvent[] }>(`/api/shots?${qs}`);
  },

  listRuns: (roomId?: string) => {
    const qs = roomId ? `?room_id=${encodeURIComponent(roomId)}` : "";
    return req<{ runs: GrowRun[] }>(`/api/runs${qs}`);
  },

  saveRun: (body: {
    room_id: string;
    name: string;
    cultivar: string;
    notes?: string;
  }) =>
    req<{ run: GrowRun }>("/api/runs", {
      method: "POST",
      body: JSON.stringify(body),
    }),

  listAlerts: (onlyActive = false) =>
    req<{ alerts: AlertRecord[] }>(`/api/alerts?only_active=${onlyActive}`),

  dismissAlert: (alertId: string) =>
    req<{ dismissed: boolean }>(`/api/alerts/${alertId}/dismiss`, {
      method: "POST",
    }),

  listAlertRules: () => req<{ rules: AlertRule[] }>("/api/alert-rules"),

  upsertAlertRule: (rule: AlertRule) =>
    req<{ rule: AlertRule }>("/api/alert-rules", {
      method: "POST",
      body: JSON.stringify(rule),
    }),

  deleteAlertRule: (ruleId: string) =>
    req<{ deleted: boolean }>(`/api/alert-rules/${ruleId}`, {
      method: "DELETE",
    }),

  errorCodes: () => req<{ codes: ErrorCodeInfo[] }>("/api/error-codes"),

  listChanges: () => req<{ changes: ChangeLogEntry[] }>("/api/changes"),

  revertChange: (changeId: string) =>
    req<{ change: ChangeLogEntry }>(`/api/changes/${changeId}/revert`, {
      method: "POST",
    }),

  getSettings: () => req<{ settings: AppSettings }>("/api/settings"),

  saveSettings: (
    body: Partial<AppSettings> & { ha_token?: string; ai_api_key?: string },
  ) =>
    req<{ settings: AppSettings }>("/api/settings", {
      method: "PUT",
      body: JSON.stringify(body),
    }),

  searchHaEntities: (q: string, domain?: string) => {
    const qs = new URLSearchParams({ q });
    if (domain) qs.set("domain", domain);
    return req<{ entities: HaEntity[] }>(`/api/ha/entities?${qs}`);
  },

  testHaConnection: (ha_url: string, ha_token?: string) =>
    req<{ connected: boolean }>("/api/ha/test", {
      method: "POST",
      body: JSON.stringify({ ha_url, ha_token }),
    }),

  watchdogBlueprint: () =>
    req<{ filename: string; yaml: string }>("/api/ha/blueprint"),

  demoStep: (minutes = 30) =>
    req<{ stepped_minutes: number }>("/api/demo/step", {
      method: "POST",
      body: JSON.stringify({ minutes }),
    }),

  demoToggleLights: (roomId: string) =>
    req<{ lights_on: boolean }>(`/api/demo/toggle-lights/${roomId}`, {
      method: "POST",
    }),

  demoReset: () => req<{ reset: boolean }>("/api/demo/reset", { method: "POST" }),
};
