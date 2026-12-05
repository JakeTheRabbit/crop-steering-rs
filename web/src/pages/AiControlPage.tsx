import * as React from "react";
import {
  Bot,
  CheckCircle2,
  MessageSquare,
  Play,
  RotateCcw,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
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
import { Dialog } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { Progress, TabsList } from "@/components/ui/progress";
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import type {
  AiAskAnswer,
  AiDecision,
  AiPowers,
  AppSettings,
  OverviewResponse,
} from "@/lib/types";
import { fmtDateTime } from "@/lib/utils";

const DEFAULT_POWERS: AiPowers = {
  advance_phase: true,
  ramp_control: true,
  set_probe_aside: true,
  ec_mode: true,
  nudge_setpoints: true,
  plan_catch_up: true,
  set_targets_from_achievable: false,
  tune_shot_sizes: false,
};

const POWER_META: {
  key: keyof AiPowers;
  title: string;
  judges: string;
  desc: string;
  ownerAuthority?: boolean;
}[] = [
  {
    key: "advance_phase",
    title: "Advance Phase Early",
    judges: "dawn · dusk",
    desc: "Start morning P1 ramp or generative evening P3 dryback early (forward-only, inside envelope).",
  },
  {
    key: "ramp_control",
    title: "Morning Ramp Hand-Over",
    judges: "ramp",
    desc: "End P1 ramp early when substrate saturates or plateaus after minimum ramp shots.",
  },
  {
    key: "set_probe_aside",
    title: "Quarantine Suspect Probe",
    judges: "probe (CS-704)",
    desc: "Set aside a drifting or unseated probe so the zone safely copies its closest healthy sibling.",
  },
  {
    key: "ec_mode",
    title: "Closed-Loop EC Steering Mode",
    judges: "salt",
    desc: "Enable or hold EC PID re-water offsetting when pore EC drifts from target.",
  },
  {
    key: "nudge_setpoints",
    title: "Bounded Setpoint Nudges",
    judges: "setpoints",
    desc: "Nudge P2 shot size or re-water threshold by ±0.5 inside strict daily bounds (never < 3% shot).",
  },
  {
    key: "plan_catch_up",
    title: "Grow-Plan Stage Catch-Up",
    judges: "plan",
    desc: "Apply today's armed grow-plan stage targets when behind schedule.",
  },
  {
    key: "set_targets_from_achievable",
    title: "Autonomous Target Ladder",
    judges: "targets",
    desc: "Write field capacity, P1 target, P2 re-water, and dryback directly from Vmax achievable curves (clamped & reversible).",
    ownerAuthority: true,
  },
  {
    key: "tune_shot_sizes",
    title: "Autonomous Shot Sizing",
    judges: "shotsize",
    desc: "Tune P1 ramp and P2 maintenance shot sizes autonomously from recent runoff & uptake scorecards.",
    ownerAuthority: true,
  },
];

function outcomeBadge(outcome: string) {
  if (outcome === "acted") return { variant: "success" as const, label: "Acted" };
  if (outcome === "would_act")
    return { variant: "info" as const, label: "Would Act (Dry Run)" };
  if (outcome === "advice")
    return { variant: "secondary" as const, label: "Advice" };
  if (outcome === "refused_power_off")
    return { variant: "outline" as const, label: "Power Off" };
  if (outcome === "refused_low_confidence")
    return { variant: "warning" as const, label: "Low Confidence" };
  return { variant: "destructive" as const, label: "Envelope Refused" };
}

interface AiControlPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function AiControlPage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: AiControlPageProps) {
  const bundle =
    overview.rooms.find((b) => b.room.id === selectedRoomId) ??
    overview.rooms[0];

  const [tab, setTab] = React.useState("decisions");
  const [decisions, setDecisions] = React.useState<AiDecision[]>([]);
  const [settings, setSettings] = React.useState<AppSettings | null>(null);
  const [apiKey, setApiKey] = React.useState("");
  const [runningCycle, setRunningCycle] = React.useState(false);
  const [savingSettings, setSavingSettings] = React.useState(false);

  // Ask AI state
  const [question, setQuestion] = React.useState("");
  const [asking, setAsking] = React.useState(false);
  const [answers, setAnswers] = React.useState<AiAskAnswer[]>([]);

  // Confirmation modal for enabling Full Authority powers or switching off Dry Run
  const [confirmAction, setConfirmAction] = React.useState<{
    title: string;
    description: string;
    onConfirm: () => Promise<void>;
  } | null>(null);

  const load = React.useCallback(async () => {
    if (!bundle) return;
    const [dRes, sRes] = await Promise.all([
      api.aiDecisions(bundle.room.id, 60),
      api.getSettings(),
    ]);
    setDecisions(dRes.decisions);
    setSettings(sRes.settings);
  }, [bundle?.room.id]);

  React.useEffect(() => {
    load();
  }, [load]);

  if (!bundle) return null;
  const { room } = bundle;
  const powers: AiPowers = room.ai_powers ?? DEFAULT_POWERS;

  async function runCycleNow() {
    setRunningCycle(true);
    try {
      const { cycle } = await api.aiRunCycle(room.id);
      onNotify(
        cycle.dry_run
          ? `Dry-run cycle complete: ${cycle.would_act_count} would act, ${cycle.refused_count} refused`
          : `Autonomous cycle complete: ${cycle.acted_count} acted, ${cycle.refused_count} refused`,
      );
      await load();
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "AI cycle failed");
    } finally {
      setRunningCycle(false);
    }
  }

  async function updatePowers(next: AiPowers) {
    try {
      await api.patchAiPowers(room.id, next);
      onNotify(`Updated AI powers for ${room.name}`);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to update AI powers");
    }
  }

  function handlePowerToggle(
    meta: (typeof POWER_META)[number],
    checked: boolean,
  ) {
    const next = { ...powers, [meta.key]: checked };
    if (meta.ownerAuthority && checked) {
      setConfirmAction({
        title: `Enable Owner Full Authority: ${meta.title}?`,
        description:
          "This grants the AI judge permission to write zone setpoints autonomously (still clamped fail-closed to safe ranges, logged in Change Log, and auto-reverted on rescue shots).",
        onConfirm: async () => {
          await updatePowers(next);
          setConfirmAction(null);
        },
      });
    } else {
      updatePowers(next);
    }
  }

  function handleDryRunToggle(dryRun: boolean) {
    if (!settings) return;
    if (!dryRun) {
      setConfirmAction({
        title: "Switch AI Control from Dry Run to Autonomous Mode?",
        description:
          "In Autonomous mode, AI judges with enabled powers and dual-phrasing consensus will actively adjust phases and setpoints inside hard safety envelopes. Hardware switches, kill switch, and daily caps remain strictly code-owned.",
        onConfirm: async () => {
          const res = await api.saveSettings({ ai_dry_run: false, ai_enabled: true });
          setSettings(res.settings);
          onNotify("AI Control is now LIVE (Autonomous Mode)");
          setConfirmAction(null);
        },
      });
    } else {
      api.saveSettings({ ai_dry_run: true }).then((res) => {
        setSettings(res.settings);
        onNotify("Switched AI Control to Dry Run (Shadow Mode)");
      });
    }
  }

  async function saveProviderSettings(e: React.FormEvent) {
    e.preventDefault();
    if (!settings) return;
    setSavingSettings(true);
    try {
      const res = await api.saveSettings({
        ai_enabled: settings.ai_enabled,
        ai_provider: settings.ai_provider,
        ai_dry_run: settings.ai_dry_run,
        ai_api_url: settings.ai_api_url,
        ai_model: settings.ai_model,
        ai_daily_budget_calls: settings.ai_daily_budget_calls,
        ai_daily_budget_usd: settings.ai_daily_budget_usd,
        ai_confidence_min: settings.ai_confidence_min,
        ai_strict_confidence_min: settings.ai_strict_confidence_min,
        ai_strict_gate_active: settings.ai_strict_gate_active,
        ai_api_key: apiKey || undefined,
      });
      setSettings(res.settings);
      setApiKey("");
      onNotify("Saved AI Control provider & safety gate settings");
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to save AI settings");
    } finally {
      setSavingSettings(false);
    }
  }

  async function revertAiChange(changeId: string) {
    try {
      await api.revertChange(changeId);
      onNotify("Reverted AI setpoint change and restored previous targets");
      load();
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Revert failed");
    }
  }

  async function submitQuestion(qText?: string) {
    const q = (qText ?? question).trim();
    if (!q) return;
    setAsking(true);
    try {
      const { answer } = await api.aiAsk(room.id, q);
      setAnswers((prev) => [answer, ...prev]);
      setQuestion("");
      load();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Ask AI failed");
    } finally {
      setAsking(false);
    }
  }

  const budgetPct = settings
    ? Math.min(
        100,
        Math.max(
          (settings.ai_calls_today / Math.max(1, settings.ai_daily_budget_calls)) * 100,
          (settings.ai_spend_today_usd / Math.max(0.01, settings.ai_daily_budget_usd)) * 100,
        ),
      )
    : 0;

  return (
    <div className="space-y-6">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2">
            <h1 className="text-xl font-semibold tracking-tight">
              AI Control · {room.name}
            </h1>
            {settings && (
              <Badge
                variant={
                  !settings.ai_enabled
                    ? "secondary"
                    : settings.ai_dry_run
                      ? "info"
                      : "success"
                }
              >
                {!settings.ai_enabled
                  ? "Disabled"
                  : settings.ai_dry_run
                    ? "Dry Run (Shadow)"
                    : "Autonomous Active"}
              </Badge>
            )}
          </div>
          <p className="text-sm text-muted-foreground">
            8 granular AI judges with dual-phrasing consensus, hard safety envelopes, daily budget caps, and automatic rollback on rescue shots.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          {settings && (
            <div className="flex items-center gap-2 rounded-md border px-3 py-1.5 text-xs">
              <span className="font-medium">Dry Run</span>
              <Switch
                checked={settings.ai_dry_run}
                onCheckedChange={handleDryRunToggle}
              />
            </div>
          )}
          <Button onClick={runCycleNow} disabled={runningCycle || !settings?.ai_enabled}>
            <Play className="h-4 w-4" />
            {runningCycle ? "Running Judges..." : "Run Judges Now"}
          </Button>
        </div>
      </div>

      {/* Rescue Rollback Pause Banner */}
      {room.ai_paused_until && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-amber-500/40 bg-amber-500/10 p-4 text-sm">
          <div className="flex items-start gap-2.5">
            <ShieldAlert className="h-5 w-5 text-amber-500 shrink-0 mt-0.5" />
            <div>
              <p className="font-semibold">
                AI Setpoint Writes Paused After Rescue Rollback (CS-404)
              </p>
              <p className="text-xs text-muted-foreground mt-0.5">
                Paused until {fmtDateTime(room.ai_paused_until)}. Previous targets were automatically restored.
              </p>
            </div>
          </div>
          <Button
            size="sm"
            variant="outline"
            onClick={async () => {
              await api.aiResume(room.id);
              onNotify("Resumed AI setpoint authority");
              onRefresh();
            }}
          >
            Resume AI Now
          </Button>
        </div>
      )}

      {/* Status KPIs */}
      {settings && (
        <div className="grid gap-4 sm:grid-cols-3">
          <Card>
            <CardContent className="p-4 space-y-1">
              <p className="text-xs text-muted-foreground">Active Provider & Model</p>
              <p className="text-base font-semibold capitalize">
                {settings.ai_provider.replace("_", " ")}
              </p>
              <p className="text-xs font-mono text-muted-foreground truncate">
                {settings.ai_provider === "deterministic"
                  ? "Built-in deterministic judge council"
                  : settings.ai_model}
              </p>
            </CardContent>
          </Card>

          <Card>
            <CardContent className="p-4 space-y-2">
              <div className="flex items-center justify-between text-xs text-muted-foreground tabular-nums">
                <span>Daily Budget (Calls / USD)</span>
                <span>
                  {settings.ai_calls_today}/{settings.ai_daily_budget_calls} · $
                  {settings.ai_spend_today_usd.toFixed(3)}/$
                  {settings.ai_daily_budget_usd.toFixed(2)}
                </span>
              </div>
              <Progress
                value={budgetPct}
                indicatorClassName={budgetPct >= 80 ? "bg-amber-500" : "bg-emerald-600"}
              />
              <p className="text-[11px] text-muted-foreground">
                CS-706 warns at 80% · CS-708 falls back to rules at 100%
              </p>
            </CardContent>
          </Card>

          <Card>
            <CardContent className="p-4 space-y-1">
              <div className="flex items-center justify-between">
                <p className="text-xs text-muted-foreground">Hard Safety Envelope</p>
                <ShieldCheck className="h-4 w-4 text-emerald-500" />
              </div>
              <p className="text-base font-semibold">
                {Object.values(powers).filter(Boolean).length} / 8 Powers Active
              </p>
              <p className="text-xs text-muted-foreground tabular-nums">
                Min confidence:{" "}
                {Math.round(
                  (settings.ai_strict_gate_active
                    ? settings.ai_strict_confidence_min
                    : settings.ai_confidence_min) * 100,
                )}
                % · Hardware always code-owned
              </p>
            </CardContent>
          </Card>
        </div>
      )}

      {/* Workspace Tabs */}
      <TabsList
        value={tab}
        onChange={setTab}
        items={[
          { value: "decisions", label: "Decision Ledger", badge: decisions.length },
          { value: "powers", label: "Powers & Provider" },
          { value: "ask", label: "Ask AI (Why)" },
        ]}
      />

      {tab === "decisions" ? (
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="text-base">AI Judge Decision Ledger</CardTitle>
            <CardDescription>
              Every judge call, confidence score, dual-phrasing agreement, safety envelope verdict, and 1-click revert.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            {decisions.length === 0 ? (
              <p className="py-8 text-center text-sm text-muted-foreground">
                No AI judge decisions yet. Click <strong>Run Judges Now</strong> to evaluate {room.name}.
              </p>
            ) : (
              decisions.map((d) => {
                const ob = outcomeBadge(d.outcome);
                const hasChanges =
                  d.proposed_changes && Object.keys(d.proposed_changes).length > 0;
                return (
                  <div
                    key={d.id}
                    className="rounded-lg border p-4 space-y-2 text-sm"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <Badge variant="outline" className="font-mono uppercase">
                          {d.judge}
                        </Badge>
                        <Badge variant={ob.variant}>{ob.label}</Badge>
                        {d.zone_name && (
                          <span className="font-medium">{d.zone_name}</span>
                        )}
                        <span className="text-xs font-mono text-muted-foreground">
                          {d.verdict}
                        </span>
                      </div>
                      <div className="flex items-center gap-2 text-xs text-muted-foreground tabular-nums">
                        <span>{Math.round(d.confidence * 100)}% conf</span>
                        {d.dual_agreed && (
                          <Badge variant="secondary" className="text-[10px]">
                            <CheckCircle2 className="h-3 w-3 text-emerald-500" />{" "}
                            2× agreed
                          </Badge>
                        )}
                        <span>{fmtDateTime(d.at)}</span>
                        {d.applied_change_id && (
                          <Button
                            size="sm"
                            variant="outline"
                            className="h-6 px-2 text-xs"
                            onClick={() => revertAiChange(d.applied_change_id!)}
                          >
                            <RotateCcw className="h-3 w-3" /> Revert
                          </Button>
                        )}
                      </div>
                    </div>

                    <p className="text-xs text-muted-foreground whitespace-pre-wrap leading-relaxed">
                      {d.reasoning}
                    </p>

                    {hasChanges && (
                      <pre className="rounded-md bg-muted/60 px-3 py-1.5 text-[11px] font-mono overflow-x-auto">
                        {JSON.stringify(d.proposed_changes)}
                      </pre>
                    )}
                  </div>
                );
              })
            )}
          </CardContent>
        </Card>
      ) : tab === "powers" ? (
        <div className="grid gap-5 lg:grid-cols-2">
          {/* 8 Granular Powers Checklist */}
          <Card>
            <CardHeader>
              <CardTitle className="text-base flex items-center gap-2">
                <Sparkles className="h-4 w-4" /> Room AI Powers ({room.name})
              </CardTitle>
              <CardDescription>
                Control exactly what the AI is allowed to change. When a power is OFF, its judge still logs advice.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-3">
              {POWER_META.map((m) => (
                <div
                  key={m.key}
                  className="flex items-start justify-between gap-3 rounded-lg border p-3"
                >
                  <div className="space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium">{m.title}</span>
                      <Badge variant="outline" className="text-[10px] font-mono">
                        {m.judges}
                      </Badge>
                      {m.ownerAuthority && (
                        <Badge variant="warning" className="text-[10px]">
                          Full Authority
                        </Badge>
                      )}
                    </div>
                    <p className="text-xs text-muted-foreground">{m.desc}</p>
                  </div>
                  <Switch
                    checked={powers[m.key]}
                    onCheckedChange={(v) => handlePowerToggle(m, v)}
                  />
                </div>
              ))}
            </CardContent>
          </Card>

          {/* Provider, Router & Envelope Settings */}
          <Card>
            <CardHeader>
              <CardTitle className="text-base flex items-center gap-2">
                <Bot className="h-4 w-4" /> AI Provider, Router & Budget
              </CardTitle>
              <CardDescription>
                Works out-of-the-box with deterministic judges, or plug in Anthropic Claude / any OpenAI-compatible router (OpenRouter, Ollama, LiteLLM).
              </CardDescription>
            </CardHeader>
            <CardContent>
              {settings && (
                <form onSubmit={saveProviderSettings} className="space-y-4">
                  <div className="flex items-center justify-between rounded-lg border p-3">
                    <div>
                      <p className="text-sm font-medium">Enable AI Control</p>
                      <p className="text-xs text-muted-foreground">
                        Off = pure deterministic steering rules only
                      </p>
                    </div>
                    <Switch
                      checked={settings.ai_enabled}
                      onCheckedChange={(v) =>
                        setSettings({ ...settings, ai_enabled: v })
                      }
                    />
                  </div>

                  <div className="space-y-1.5">
                    <Label>AI Provider</Label>
                    <select
                      value={settings.ai_provider}
                      onChange={(e) => {
                        const p = e.target.value;
                        const defaultUrl =
                          p === "openai_compatible"
                            ? "https://api.openai.com/v1/chat/completions"
                            : "https://api.anthropic.com/v1/messages";
                        const defaultModel =
                          p === "openai_compatible"
                            ? "gpt-4o-mini"
                            : "claude-sonnet-4-20250514";
                        setSettings({
                          ...settings,
                          ai_provider: p,
                          ai_api_url: defaultUrl,
                          ai_model: defaultModel,
                        });
                      }}
                      className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm"
                    >
                      <option value="deterministic">
                        Built-in Deterministic Judges (Free / Offline)
                      </option>
                      <option value="anthropic">
                        Anthropic Claude (Messages API / Compatible Router)
                      </option>
                      <option value="openai_compatible">
                        OpenAI-Compatible (OpenAI / OpenRouter / Ollama / LiteLLM)
                      </option>
                    </select>
                  </div>

                  {settings.ai_provider !== "deterministic" && (
                    <>
                      <div className="space-y-1.5">
                        <Label>API Endpoint / Router URL</Label>
                        <Input
                          value={settings.ai_api_url}
                          onChange={(e) =>
                            setSettings({ ...settings, ai_api_url: e.target.value })
                          }
                        />
                      </div>

                      <div className="grid grid-cols-2 gap-3">
                        <div className="space-y-1.5">
                          <Label>Model Name</Label>
                          <Input
                            value={settings.ai_model}
                            onChange={(e) =>
                              setSettings({ ...settings, ai_model: e.target.value })
                            }
                          />
                        </div>
                        <div className="space-y-1.5">
                          <div className="flex justify-between">
                            <Label>API Key</Label>
                            {settings.ai_key_configured && (
                              <Badge variant="success">Saved</Badge>
                            )}
                          </div>
                          <Input
                            type="password"
                            value={apiKey}
                            onChange={(e) => setApiKey(e.target.value)}
                            placeholder="sk-..."
                          />
                        </div>
                      </div>
                    </>
                  )}

                  <div className="grid grid-cols-2 gap-3">
                    <div className="space-y-1.5">
                      <Label>Daily Budget (USD)</Label>
                      <Input
                        type="number"
                        step="0.5"
                        min={0}
                        max={1000}
                        value={settings.ai_daily_budget_usd}
                        onChange={(e) =>
                          setSettings({
                            ...settings,
                            ai_daily_budget_usd: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>Daily Call Cap</Label>
                      <Input
                        type="number"
                        min={1}
                        max={5000}
                        value={settings.ai_daily_budget_calls}
                        onChange={(e) =>
                          setSettings({
                            ...settings,
                            ai_daily_budget_calls: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>Min Confidence Gate (0.5–0.99)</Label>
                      <Input
                        type="number"
                        step="0.05"
                        min={0.5}
                        max={0.99}
                        value={settings.ai_confidence_min}
                        onChange={(e) =>
                          setSettings({
                            ...settings,
                            ai_confidence_min: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>Strict Gate (CS-707)</Label>
                      <div className="flex h-9 items-center justify-between rounded-md border px-3">
                        <span className="text-xs text-muted-foreground">
                          ≥ {Math.round(settings.ai_strict_confidence_min * 100)}%
                        </span>
                        <Switch
                          checked={settings.ai_strict_gate_active}
                          onCheckedChange={(v) =>
                            setSettings({ ...settings, ai_strict_gate_active: v })
                          }
                        />
                      </div>
                    </div>
                  </div>

                  <Button type="submit" disabled={savingSettings}>
                    {savingSettings ? "Saving..." : "Save AI Configuration"}
                  </Button>
                </form>
              )}
            </CardContent>
          </Card>
        </div>
      ) : (
        /* Ask AI (`Why`) Tab */
        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <MessageSquare className="h-4 w-4" /> Ask AI About {room.name}
            </CardTitle>
            <CardDescription>
              Ask why a shot fired, how pore EC is trending, or what to adjust tomorrow. Entity IDs and keys are scrubbed automatically.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="flex flex-wrap gap-2">
              {[
                "Why did the last shot fire?",
                "Are any zones stacking pore EC too fast?",
                "Recommend tomorrow's targets for this room",
              ].map((prompt) => (
                <Button
                  key={prompt}
                  size="sm"
                  variant="outline"
                  className="text-xs"
                  disabled={asking}
                  onClick={() => submitQuestion(prompt)}
                >
                  {prompt}
                </Button>
              ))}
            </div>

            <form
              onSubmit={(e) => {
                e.preventDefault();
                submitQuestion();
              }}
              className="flex gap-2"
            >
              <Input
                placeholder={`Ask anything about ${room.name}...`}
                value={question}
                onChange={(e) => setQuestion(e.target.value)}
              />
              <Button type="submit" disabled={asking || !question.trim()}>
                <Send className="h-4 w-4" /> {asking ? "Thinking..." : "Ask"}
              </Button>
            </form>

            <div className="space-y-3">
              {answers.map((a, i) => (
                <div key={i} className="rounded-lg border p-4 space-y-2 text-sm">
                  <div className="flex items-center justify-between">
                    <span className="font-medium">{a.question}</span>
                    <Badge variant="secondary" className="text-[10px]">
                      {a.provider}
                    </Badge>
                  </div>
                  <p className="text-xs text-muted-foreground whitespace-pre-wrap leading-relaxed">
                    {a.answer}
                  </p>
                </div>
              ))}
            </div>
          </CardContent>
        </Card>
      )}

      {/* Confirmation Dialog for Full Authority / Autonomous Mode */}
      <Dialog
        open={confirmAction !== null}
        onOpenChange={(o) => !o && setConfirmAction(null)}
        title={confirmAction?.title ?? "Confirm AI Authority"}
        description={confirmAction?.description}
        footer={
          <>
            <Button variant="outline" onClick={() => setConfirmAction(null)}>
              Cancel
            </Button>
            <Button onClick={() => confirmAction?.onConfirm()}>Confirm</Button>
          </>
        }
      >
        <p className="text-xs text-muted-foreground">
          Non-negotiable code safety: the AI can never bypass the kill switch,
          valve readback latch (CS-301), max shot cap (CS-203), daily water
          limit, or rescue floor.
        </p>
      </Dialog>
    </div>
  );
}
