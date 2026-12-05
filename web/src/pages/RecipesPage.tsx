import * as React from "react";
import {
  BookOpen,
  Copy,
  Download,
  Moon,
  Plus,
  RotateCcw,
  Save,
  Sparkles,
  Sun,
  Trash2,
  Upload,
  Wand2,
} from "lucide-react";
import {
  CartesianGrid,
  ComposedChart,
  Line,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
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
import { TabsList } from "@/components/ui/progress";
import { api } from "@/lib/api";
import { buildStageHourlyProfile, calcVpd } from "@/lib/athena-recipes";
import type {
  HourlySetpoint,
  OverviewResponse,
  RecipeStage,
  StrainRecipe,
  SubstrateProfile,
} from "@/lib/types";

interface RecipesPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

export function RecipesPage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: RecipesPageProps) {
  const [recipes, setRecipes] = React.useState<StrainRecipe[]>([]);
  const [selectedId, setSelectedId] = React.useState<string>("");
  const [draft, setDraft] = React.useState<StrainRecipe | null>(null);
  const [search, setSearch] = React.useState("");
  const [subFilter, setSubFilter] = React.useState<"all" | SubstrateProfile>("all");
  const [tab, setTab] = React.useState("hourly");

  // Hourly Day Studio state
  const [day, setDay] = React.useState(34);
  const [dayHours, setDayHours] = React.useState<HourlySetpoint[]>([]);
  const [dayNote, setDayNote] = React.useState("");
  const [chartView, setChartView] = React.useState<"climate" | "light" | "steering">("climate");
  const [bulkScope, setBulkScope] = React.useState<"day" | "night" | "all">("day");
  const [bulkParam, setBulkParam] = React.useState<
    "temp_c" | "rh_pct" | "co2_ppm" | "ppfd" | "feed_ec" | "pore_ec_target" | "dryback_target_pct"
  >("temp_c");
  const [bulkDelta, setBulkDelta] = React.useState("0.5");

  // Apply to Room dialog
  const [applyOpen, setApplyOpen] = React.useState(false);
  const [targetRoomId, setTargetRoomId] = React.useState<string>(
    selectedRoomId !== "all" ? selectedRoomId : (overview.rooms[0]?.room.id ?? "flower-1"),
  );
  const [enableClimateFollow, setEnableClimateFollow] = React.useState(true);
  const [saving, setSaving] = React.useState(false);
  const fileRef = React.useRef<HTMLInputElement | null>(null);

  const load = React.useCallback(async () => {
    const res = await api.listRecipes();
    setRecipes(res.recipes);
    if (!selectedId && res.recipes.length > 0) {
      setSelectedId(res.recipes[0].id);
      setDraft(structuredClone(res.recipes[0]));
    }
  }, [selectedId]);

  React.useEffect(() => {
    load();
  }, [load]);

  // Select recipe when selectedId changes
  React.useEffect(() => {
    const found = recipes.find((r) => r.id === selectedId);
    if (found) {
      setDraft(structuredClone(found));
      setDay((d) => Math.min(Math.max(1, d), found.total_days));
    }
  }, [selectedId, recipes]);

  // Resolve active 24h hours for `(draft, day)`
  const activeStage = React.useMemo(() => {
    if (!draft) return null;
    return (
      draft.stages.find((s) => day >= s.start_day && day <= s.end_day) ??
      draft.stages[draft.stages.length - 1] ??
      null
    );
  }, [draft, day]);

  const activeOverride = React.useMemo(() => {
    if (!draft) return null;
    return draft.day_overrides.find((o) => o.day === day) ?? null;
  }, [draft, day]);

  React.useEffect(() => {
    if (!draft || !activeStage) return;
    if (activeOverride) {
      setDayHours(structuredClone(activeOverride.hours));
      setDayNote(activeOverride.note);
    } else {
      const base =
        activeStage.hourly_profile.length === 24
          ? activeStage.hourly_profile
          : buildStageHourlyProfile(activeStage);
      setDayHours(structuredClone(base));
      setDayNote("");
    }
  }, [draft?.id, day, activeStage?.id, activeOverride?.day]);

  const filteredRecipes = recipes.filter((r) => {
    if (subFilter !== "all" && r.substrate !== subFilter) return false;
    const q = search.trim().toLowerCase();
    if (!q) return true;
    return (
      r.strain.toLowerCase().includes(q) ||
      r.archetype.toLowerCase().includes(q) ||
      r.athena_line.toLowerCase().includes(q) ||
      r.tags.some((t) => t.toLowerCase().includes(q))
    );
  });

  function updateHour<K extends keyof HourlySetpoint>(
    hourIdx: number,
    key: K,
    val: HourlySetpoint[K],
  ) {
    setDayHours((prev) =>
      prev.map((h, i) => {
        if (i !== hourIdx) return h;
        const next = { ...h, [key]: val };
        if (key === "temp_c" || key === "rh_pct") {
          next.vpd_kpa = calcVpd(next.temp_c, next.rh_pct);
        }
        if (key === "lights_on" && val === false) {
          next.ppfd = 0;
        }
        return next;
      }),
    );
  }

  function applyBulkShift() {
    const delta = Number(bulkDelta);
    if (!Number.isFinite(delta) || delta === 0) return;
    setDayHours((prev) =>
      prev.map((h) => {
        const match =
          bulkScope === "all" ||
          (bulkScope === "day" && h.lights_on) ||
          (bulkScope === "night" && !h.lights_on);
        if (!match) return h;
        const nextVal = Math.max(0, Number((h[bulkParam] + delta).toFixed(2)));
        const next = { ...h, [bulkParam]: nextVal };
        if (bulkParam === "temp_c" || bulkParam === "rh_pct") {
          next.vpd_kpa = calcVpd(next.temp_c, next.rh_pct);
        }
        return next;
      }),
    );
    onNotify(`Applied ${delta >= 0 ? "+" : ""}${delta} to ${bulkParam} (${bulkScope} hours)`);
  }

  async function saveDayAsOverride() {
    if (!draft) return;
    setSaving(true);
    try {
      const next = structuredClone(draft);
      const cleanNote = dayNote.trim() || `Custom hourly schedule for Day ${day}`;
      const idx = next.day_overrides.findIndex((o) => o.day === day);
      if (idx >= 0) {
        next.day_overrides[idx] = { day, note: cleanNote, hours: dayHours };
      } else {
        next.day_overrides.push({ day, note: cleanNote, hours: dayHours });
        next.day_overrides.sort((a, b) => a.day - b.day);
      }
      const res = await api.saveRecipe(next);
      setDraft(res.recipe);
      onNotify(`Saved custom 24h override for ${draft.strain} · Day ${day}`);
      load();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to save day override");
    } finally {
      setSaving(false);
    }
  }

  async function saveHoursToStage() {
    if (!draft || !activeStage) return;
    setSaving(true);
    try {
      const next = structuredClone(draft);
      const st = next.stages.find((s) => s.id === activeStage.id);
      if (st) {
        st.hourly_profile = structuredClone(dayHours);
      }
      const res = await api.saveRecipe(next);
      setDraft(res.recipe);
      onNotify(
        `Saved 24h hourly curve to stage "${activeStage.name}" (Days ${activeStage.start_day}–${activeStage.end_day})`,
      );
      load();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to save stage hours");
    } finally {
      setSaving(false);
    }
  }

  async function clearDayOverride() {
    if (!draft) return;
    const next = structuredClone(draft);
    next.day_overrides = next.day_overrides.filter((o) => o.day !== day);
    const res = await api.saveRecipe(next);
    setDraft(res.recipe);
    onNotify(`Reset Day ${day} back to stage default curve`);
    load();
  }

  async function saveEntireRecipe() {
    if (!draft) return;
    setSaving(true);
    try {
      const res = await api.saveRecipe(draft);
      setDraft(res.recipe);
      setSelectedId(res.recipe.id);
      onNotify(`Saved strain recipe "${res.recipe.strain}"`);
      load();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to save recipe");
    } finally {
      setSaving(false);
    }
  }

  async function createNewRecipe() {
    const base = recipes[0];
    const next: StrainRecipe = base
      ? {
          ...structuredClone(base),
          id: "",
          strain: `Custom Strain #${recipes.length + 1}`,
          breeder_or_lineage: "Custom Selection",
          archetype: "Custom Athena Schedule",
          day_overrides: [],
          updated_at: new Date().toISOString(),
        }
      : {
          id: "",
          strain: "New Strain",
          breeder_or_lineage: "Custom",
          archetype: "Balanced Hybrid",
          substrate: "rockwool",
          total_days: 63,
          athena_line: "Athena Pro Line",
          description: "Custom hourly-per-day strain recipe.",
          tags: ["Custom"],
          stages: [],
          day_overrides: [],
          updated_at: new Date().toISOString(),
        };
    const res = await api.saveRecipe(next);
    setRecipes((prev) => [res.recipe, ...prev]);
    setSelectedId(res.recipe.id);
    setTab("meta");
    onNotify(`Created "${res.recipe.strain}"`);
  }

  async function cloneSelected() {
    if (!draft) return;
    const clone: StrainRecipe = {
      ...structuredClone(draft),
      id: "",
      strain: `${draft.strain} (Pheno Copy)`,
      updated_at: new Date().toISOString(),
    };
    const res = await api.saveRecipe(clone);
    setRecipes((prev) => [res.recipe, ...prev]);
    setSelectedId(res.recipe.id);
    onNotify(`Cloned recipe as "${res.recipe.strain}"`);
  }

  async function removeSelected() {
    if (!draft) return;
    await api.deleteRecipe(draft.id);
    const remaining = recipes.filter((r) => r.id !== draft.id);
    setRecipes(remaining);
    setSelectedId(remaining[0]?.id ?? "");
    onNotify(`Deleted recipe "${draft.strain}"`);
  }

  async function confirmApplyToRoom() {
    if (!draft) return;
    setSaving(true);
    try {
      const res = await api.applyRecipeToRoom(
        draft.id,
        targetRoomId,
        enableClimateFollow,
      );
      onNotify(
        `Applied ${draft.strain} to ${res.room.name} (${res.zones_updated} zones + hourly climate ${enableClimateFollow ? "auto-follow ON" : "linked"})`,
      );
      setApplyOpen(false);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to apply recipe");
    } finally {
      setSaving(false);
    }
  }

  function exportRecipeJson() {
    if (!draft) return;
    const blob = new Blob([JSON.stringify(draft, null, 2)], {
      type: "application/json",
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${draft.strain.toLowerCase().replace(/[^a-z0-9]+/g, "-")}.strain-recipe.json`;
    a.click();
    URL.revokeObjectURL(url);
    onNotify(`Exported "${draft.strain}" full hourly recipe JSON`);
  }

  async function importRecipeFile(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    try {
      const parsed = JSON.parse(await file.text()) as StrainRecipe;
      if (!parsed.strain || !Array.isArray(parsed.stages)) {
        throw new Error("Invalid strain recipe JSON");
      }
      parsed.id = "";
      const res = await api.saveRecipe(parsed);
      setRecipes((prev) => [res.recipe, ...prev]);
      setSelectedId(res.recipe.id);
      onNotify(`Imported strain recipe "${res.recipe.strain}"`);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : "Failed to import recipe");
    } finally {
      if (fileRef.current) fileRef.current.value = "";
    }
  }

  function updateStageField<K extends keyof RecipeStage>(
    stageIdx: number,
    key: K,
    val: RecipeStage[K],
  ) {
    setDraft((prev) => {
      if (!prev) return prev;
      const next = structuredClone(prev);
      const st = next.stages[stageIdx];
      st[key] = val;
      st.day_vpd_kpa = calcVpd(st.day_temp_c, st.day_rh_pct);
      st.night_vpd_kpa = calcVpd(st.night_temp_c, st.night_rh_pct);
      st.hourly_profile = buildStageHourlyProfile(st);
      return next;
    });
  }

  const chartData = dayHours.map((h) => ({
    ...h,
    label: `${String(h.hour).padStart(2, "0")}:00`,
  }));

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <BookOpen className="h-5 w-5 text-primary" />
            Strain Recipe Library · Hourly Per-Day Studio
          </h1>
          <p className="text-sm text-muted-foreground">
            Athena-calibrated strain blueprints configurable down to the exact hour (00:00–23:00) for every day — Temp, RH, VPD, CO₂, PPFD, Feed EC/pH & Substrate Steering.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" variant="outline" onClick={createNewRecipe}>
            <Plus className="h-4 w-4" /> New Strain
          </Button>
          <input
            ref={fileRef}
            type="file"
            accept=".json,application/json"
            className="hidden"
            onChange={importRecipeFile}
          />
          <Button
            size="sm"
            variant="outline"
            onClick={() => fileRef.current?.click()}
          >
            <Upload className="h-4 w-4" /> Import
          </Button>
          {draft && (
            <>
              <Button size="sm" variant="outline" onClick={exportRecipeJson}>
                <Download className="h-4 w-4" /> Export
              </Button>
              <Button size="sm" onClick={() => setApplyOpen(true)}>
                <Sparkles className="h-4 w-4" /> Apply to Room
              </Button>
            </>
          )}
        </div>
      </div>

      {/* Strain Selector Strip */}
      <div className="space-y-3">
        <div className="flex flex-wrap items-center gap-2">
          <Input
            placeholder="Filter strains, Athena line, tags..."
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            className="max-w-xs h-9"
          />
          <div className="flex gap-1">
            {(["all", "rockwool", "coco"] as const).map((f) => (
              <Button
                key={f}
                size="sm"
                variant={subFilter === f ? "secondary" : "outline"}
                className="h-9 capitalize text-xs"
                onClick={() => setSubFilter(f)}
              >
                {f}
              </Button>
            ))}
          </div>
        </div>

        <div className="flex overflow-x-auto lg:grid lg:grid-cols-5 gap-2.5 pb-1 snap-x">
          {filteredRecipes.map((r) => {
            const active = r.id === selectedId;
            return (
              <button
                key={r.id}
                type="button"
                onClick={() => setSelectedId(r.id)}
                className={`shrink-0 w-60 lg:w-auto snap-start rounded-xl border p-3.5 text-left transition-colors cursor-pointer space-y-1.5 ${
                  active
                    ? "border-primary bg-primary/10"
                    : "bg-card hover:bg-accent/60"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <p className="font-semibold text-sm truncate">{r.strain}</p>
                  <Badge variant="outline" className="capitalize text-[10px]">
                    {r.substrate}
                  </Badge>
                </div>
                <p className="text-[11px] text-muted-foreground line-clamp-1">
                  {r.archetype}
                </p>
                <div className="flex items-center justify-between text-[11px] text-muted-foreground pt-1 tabular-nums">
                  <span>{r.total_days}d · {r.stages.length} stages</span>
                  <span className="font-medium text-foreground/80">
                    {r.athena_line.replace("Athena ", "")}
                  </span>
                </div>
                {r.day_overrides.length > 0 && (
                  <Badge variant="info" className="text-[10px]">
                    {r.day_overrides.length} custom day override
                  </Badge>
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Selected Strain Full Configuration Editor */}
      {draft && (
        <div className="space-y-4">
          {/* Active Recipe Banner & Editor Tabs */}
          <Card>
            <CardContent className="p-4 flex flex-wrap items-center justify-between gap-3">
              <div className="space-y-0.5 min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <h2 className="text-base font-semibold">{draft.strain}</h2>
                  <Badge variant="info">{draft.athena_line}</Badge>
                  <Badge variant="outline" className="capitalize">
                    {draft.substrate} · {draft.total_days} Days
                  </Badge>
                </div>
                <p className="text-xs text-muted-foreground">
                  {draft.breeder_or_lineage} — {draft.description}
                </p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <TabsList
                  value={tab}
                  onChange={setTab}
                  items={[
                    { value: "hourly", label: "Hourly Day Studio" },
                    { value: "stages", label: "Stages & Formulas", badge: draft.stages.length },
                    { value: "meta", label: "Strain Info" },
                  ]}
                />
              </div>
            </CardContent>
          </Card>

          {/* TAB 1: HOURLY DAY STUDIO (Day 1..N x Hour 0..23) */}
          {tab === "hourly" && activeStage && (
            <div className="space-y-4">
              {/* Day Scrubber & Stage Quick Jump */}
              <Card>
                <CardContent className="p-4 space-y-3">
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <div className="flex flex-wrap items-center gap-2">
                      <Label className="text-xs uppercase tracking-wider text-muted-foreground">
                        Grow Day
                      </Label>
                      <Input
                        type="number"
                        min={1}
                        max={draft.total_days}
                        value={day}
                        onChange={(e) =>
                          setDay(Math.min(draft.total_days, Math.max(1, Number(e.target.value) || 1)))
                        }
                        className="w-20 h-8 text-center font-semibold tabular-nums"
                      />
                      <span className="text-xs text-muted-foreground tabular-nums">
                        / {draft.total_days} · <strong>{activeStage.name}</strong>
                      </span>
                      {activeOverride ? (
                        <Badge variant="warning">Custom Day {day} Override</Badge>
                      ) : (
                        <Badge variant="secondary">Stage Default</Badge>
                      )}
                    </div>

                    <div className="flex flex-wrap items-center gap-2">
                      {activeOverride && (
                        <Button
                          size="sm"
                          variant="ghost"
                          className="h-8 text-xs"
                          onClick={clearDayOverride}
                        >
                          <RotateCcw className="h-3.5 w-3.5" /> Reset Day {day}
                        </Button>
                      )}
                      <Button
                        size="sm"
                        variant="outline"
                        className="h-8 text-xs"
                        disabled={saving}
                        onClick={saveHoursToStage}
                      >
                        <Save className="h-3.5 w-3.5" /> Save to Stage (D{activeStage.start_day}–{activeStage.end_day})
                      </Button>
                      <Button
                        size="sm"
                        className="h-8 text-xs"
                        disabled={saving}
                        onClick={saveDayAsOverride}
                      >
                        <Sparkles className="h-3.5 w-3.5" /> Save Day {day} Override
                      </Button>
                    </div>
                  </div>

                  {/* Range Scrubber */}
                  <input
                    type="range"
                    min={1}
                    max={draft.total_days}
                    value={day}
                    onChange={(e) => setDay(Number(e.target.value))}
                    className="w-full accent-primary cursor-pointer"
                  />

                  {/* Stage Jump Pills + Override Markers */}
                  <div className="flex flex-wrap items-center gap-1.5">
                    {draft.stages.map((st) => (
                      <Button
                        key={st.id}
                        size="sm"
                        variant={st.id === activeStage.id ? "secondary" : "outline"}
                        className="h-7 text-xs"
                        onClick={() => setDay(st.start_day)}
                      >
                        {st.name} (D{st.start_day}–{st.end_day})
                      </Button>
                    ))}
                    {draft.day_overrides.map((ov) => (
                      <Button
                        key={ov.day}
                        size="sm"
                        variant={ov.day === day ? "default" : "outline"}
                        className="h-7 text-xs border-amber-500/50"
                        onClick={() => setDay(ov.day)}
                      >
                        ★ Day {ov.day}
                      </Button>
                    ))}
                  </div>

                  {activeStage.athena_formula_note && (
                    <p className="text-xs text-muted-foreground rounded-md bg-muted/50 px-3 py-2">
                      <strong>Athena Formula:</strong> {activeStage.athena_formula_note}
                    </p>
                  )}
                </CardContent>
              </Card>

              {/* 24-Hour Multi-Parameter Chart */}
              <Card>
                <CardHeader className="pb-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <CardTitle className="text-base">
                        24-Hour Curve · {draft.strain} · Day {day}
                      </CardTitle>
                      <CardDescription>
                        Live preview of hourly targets across the 24-hour photoperiod.
                      </CardDescription>
                    </div>
                    <TabsList
                      value={chartView}
                      onChange={(v) => setChartView(v as "climate" | "light" | "steering")}
                      items={[
                        { value: "climate", label: "Temp · RH · VPD" },
                        { value: "light", label: "PPFD · CO₂" },
                        { value: "steering", label: "VWC · EC · Dryback" },
                      ]}
                    />
                  </div>
                </CardHeader>
                <CardContent>
                  <div className="h-64 w-full">
                    <ResponsiveContainer width="100%" height="100%">
                      {chartView === "climate" ? (
                        <ComposedChart
                          data={chartData}
                          margin={{ top: 8, right: 12, left: -12, bottom: 0 }}
                        >
                          <CartesianGrid
                            strokeDasharray="3 3"
                            className="stroke-border"
                            vertical={false}
                          />
                          <XAxis
                            dataKey="label"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <YAxis
                            yAxisId="left"
                            domain={[14, 34]}
                            unit="°C"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <YAxis
                            yAxisId="right"
                            orientation="right"
                            domain={[0, 2.2]}
                            unit=" kPa"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <Tooltip
                            contentStyle={{
                              backgroundColor: "var(--card)",
                              borderColor: "var(--border)",
                              borderRadius: "8px",
                              fontSize: "12px",
                            }}
                          />
                          <Line
                            yAxisId="left"
                            type="monotone"
                            dataKey="temp_c"
                            name="Temp (°C)"
                            stroke="#ef4444"
                            strokeWidth={2.2}
                            dot={false}
                            isAnimationActive={false}
                          />
                          <Line
                            yAxisId="right"
                            type="monotone"
                            dataKey="vpd_kpa"
                            name="VPD (kPa)"
                            stroke="#10b981"
                            strokeWidth={2.2}
                            dot={false}
                            isAnimationActive={false}
                          />
                        </ComposedChart>
                      ) : chartView === "light" ? (
                        <ComposedChart
                          data={chartData}
                          margin={{ top: 8, right: 12, left: -12, bottom: 0 }}
                        >
                          <CartesianGrid
                            strokeDasharray="3 3"
                            className="stroke-border"
                            vertical={false}
                          />
                          <XAxis
                            dataKey="label"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <YAxis
                            yAxisId="left"
                            domain={[0, 1300]}
                            unit=" µmol"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <YAxis
                            yAxisId="right"
                            orientation="right"
                            domain={[350, 1600]}
                            unit=" ppm"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <Tooltip
                            contentStyle={{
                              backgroundColor: "var(--card)",
                              borderColor: "var(--border)",
                              borderRadius: "8px",
                              fontSize: "12px",
                            }}
                          />
                          <Line
                            yAxisId="left"
                            type="monotone"
                            dataKey="ppfd"
                            name="PPFD (µmol)"
                            stroke="#f59e0b"
                            strokeWidth={2.4}
                            dot={false}
                            isAnimationActive={false}
                          />
                          <Line
                            yAxisId="right"
                            type="monotone"
                            dataKey="co2_ppm"
                            name="CO₂ (ppm)"
                            stroke="#3b82f6"
                            strokeWidth={2}
                            dot={false}
                            isAnimationActive={false}
                          />
                        </ComposedChart>
                      ) : (
                        <ComposedChart
                          data={chartData}
                          margin={{ top: 8, right: 12, left: -12, bottom: 0 }}
                        >
                          <CartesianGrid
                            strokeDasharray="3 3"
                            className="stroke-border"
                            vertical={false}
                          />
                          <XAxis
                            dataKey="label"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <YAxis
                            yAxisId="left"
                            domain={[30, 80]}
                            unit="%"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <YAxis
                            yAxisId="right"
                            orientation="right"
                            domain={[0, 8]}
                            unit=" mS"
                            tick={{ fontSize: 11 }}
                            className="fill-muted-foreground"
                          />
                          <Tooltip
                            contentStyle={{
                              backgroundColor: "var(--card)",
                              borderColor: "var(--border)",
                              borderRadius: "8px",
                              fontSize: "12px",
                            }}
                          />
                          <Line
                            yAxisId="left"
                            type="monotone"
                            dataKey="p1_target_vwc"
                            name="P1 Target VWC (%)"
                            stroke="#2563eb"
                            strokeWidth={2}
                            dot={false}
                            isAnimationActive={false}
                          />
                          <Line
                            yAxisId="left"
                            type="monotone"
                            dataKey="p2_threshold_vwc"
                            name="P2 Re-water VWC (%)"
                            stroke="#10b981"
                            strokeDasharray="4 3"
                            strokeWidth={1.8}
                            dot={false}
                            isAnimationActive={false}
                          />
                          <Line
                            yAxisId="right"
                            type="monotone"
                            dataKey="pore_ec_target"
                            name="Pore EC Target (mS)"
                            stroke="#d97706"
                            strokeWidth={2}
                            dot={false}
                            isAnimationActive={false}
                          />
                          <Line
                            yAxisId="right"
                            type="monotone"
                            dataKey="feed_ec"
                            name="Feed EC (mS)"
                            stroke="#a855f7"
                            strokeWidth={1.6}
                            dot={false}
                            isAnimationActive={false}
                          />
                        </ComposedChart>
                      )}
                    </ResponsiveContainer>
                  </div>
                </CardContent>
              </Card>

              {/* Quick Bulk Hourly Tweaker + Full 24h Spreadsheet */}
              <Card>
                <CardHeader className="pb-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <CardTitle className="text-base">
                        Hour-by-Hour Parameter Matrix (00:00 – 23:00)
                      </CardTitle>
                      <CardDescription>
                        Click any cell to tweak Temp, RH, VPD, CO₂, PPFD, Feed EC/pH, or Substrate Steering for that exact hour.
                      </CardDescription>
                    </div>
                  </div>
                  {/* Bulk shift bar */}
                  <div className="mt-2 flex flex-wrap items-center gap-2 rounded-lg border bg-muted/30 p-2.5">
                    <span className="text-xs font-medium flex items-center gap-1.5">
                      <Wand2 className="h-3.5 w-3.5 text-primary" /> Bulk Shift:
                    </span>
                    <select
                      value={bulkScope}
                      onChange={(e) => setBulkScope(e.target.value as "day" | "night" | "all")}
                      className="h-8 rounded-md border border-input bg-background px-2 text-xs"
                    >
                      <option value="day">Lights-On Hours</option>
                      <option value="night">Lights-Off Hours</option>
                      <option value="all">All 24 Hours</option>
                    </select>
                    <select
                      value={bulkParam}
                      onChange={(e) => setBulkParam(e.target.value as typeof bulkParam)}
                      className="h-8 rounded-md border border-input bg-background px-2 text-xs"
                    >
                      <option value="temp_c">Temp (°C)</option>
                      <option value="rh_pct">RH (%)</option>
                      <option value="co2_ppm">CO₂ (ppm)</option>
                      <option value="ppfd">PPFD (µmol)</option>
                      <option value="feed_ec">Feed EC (mS)</option>
                      <option value="pore_ec_target">Pore EC (mS)</option>
                      <option value="dryback_target_pct">Dryback (%)</option>
                    </select>
                    <Input
                      type="number"
                      step="0.1"
                      value={bulkDelta}
                      onChange={(e) => setBulkDelta(e.target.value)}
                      className="h-8 w-20 text-xs tabular-nums"
                    />
                    <Button size="sm" variant="secondary" className="h-8 text-xs" onClick={applyBulkShift}>
                      Apply Delta
                    </Button>
                    <Input
                      placeholder="Optional note for Day override..."
                      value={dayNote}
                      onChange={(e) => setDayNote(e.target.value)}
                      className="h-8 flex-1 min-w-44 text-xs"
                    />
                  </div>
                </CardHeader>
                <CardContent className="overflow-x-auto">
                  <table className="w-full text-xs tabular-nums">
                    <thead>
                      <tr className="border-b text-left text-[11px] text-muted-foreground">
                        <th className="py-2 pr-2 font-medium">Hour</th>
                        <th className="py-2 pr-2 font-medium">Light</th>
                        <th className="py-2 pr-2 font-medium">PPFD</th>
                        <th className="py-2 pr-2 font-medium">Temp °C</th>
                        <th className="py-2 pr-2 font-medium">RH %</th>
                        <th className="py-2 pr-2 font-medium">VPD</th>
                        <th className="py-2 pr-2 font-medium">CO₂ ppm</th>
                        <th className="py-2 pr-2 font-medium">Feed EC</th>
                        <th className="py-2 pr-2 font-medium">Feed pH</th>
                        <th className="py-2 pr-2 font-medium">P1%</th>
                        <th className="py-2 pr-2 font-medium">P2%</th>
                        <th className="py-2 pr-2 font-medium">DB%</th>
                        <th className="py-2 pr-2 font-medium">Pore EC</th>
                        <th className="py-2 font-medium">Shot%</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y">
                      {dayHours.map((h, idx) => (
                        <tr
                          key={h.hour}
                          className={h.lights_on ? "bg-amber-500/[0.04]" : ""}
                        >
                          <td className="py-1.5 pr-2 font-mono font-medium whitespace-nowrap">
                            {String(h.hour).padStart(2, "0")}:00
                          </td>
                          <td className="py-1.5 pr-2">
                            <button
                              type="button"
                              onClick={() => updateHour(idx, "lights_on", !h.lights_on)}
                              className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px] font-medium cursor-pointer ${
                                h.lights_on
                                  ? "bg-amber-500/20 text-amber-500"
                                  : "bg-muted text-muted-foreground"
                              }`}
                            >
                              {h.lights_on ? (
                                <Sun className="h-3 w-3" />
                              ) : (
                                <Moon className="h-3 w-3" />
                              )}
                              {h.lights_on ? "ON" : "OFF"}
                            </button>
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={25}
                              value={h.ppfd}
                              onChange={(e) => updateHour(idx, "ppfd", Number(e.target.value))}
                              className="w-16 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={0.2}
                              value={h.temp_c}
                              onChange={(e) => updateHour(idx, "temp_c", Number(e.target.value))}
                              className="w-14 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={1}
                              value={h.rh_pct}
                              onChange={(e) => updateHour(idx, "rh_pct", Number(e.target.value))}
                              className="w-14 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-2 font-medium text-emerald-500 whitespace-nowrap">
                            {h.vpd_kpa.toFixed(2)}
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={50}
                              value={h.co2_ppm}
                              onChange={(e) => updateHour(idx, "co2_ppm", Number(e.target.value))}
                              className="w-16 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={0.1}
                              value={h.feed_ec}
                              onChange={(e) => updateHour(idx, "feed_ec", Number(e.target.value))}
                              className="w-13 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={0.1}
                              value={h.feed_ph}
                              onChange={(e) => updateHour(idx, "feed_ph", Number(e.target.value))}
                              className="w-13 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={0.5}
                              value={h.p1_target_vwc}
                              onChange={(e) => updateHour(idx, "p1_target_vwc", Number(e.target.value))}
                              className="w-13 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={0.5}
                              value={h.p2_threshold_vwc}
                              onChange={(e) => updateHour(idx, "p2_threshold_vwc", Number(e.target.value))}
                              className="w-13 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={1}
                              value={h.dryback_target_pct}
                              onChange={(e) => updateHour(idx, "dryback_target_pct", Number(e.target.value))}
                              className="w-13 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5 pr-1.5">
                            <input
                              type="number"
                              step={0.2}
                              value={h.pore_ec_target}
                              onChange={(e) => updateHour(idx, "pore_ec_target", Number(e.target.value))}
                              className="w-13 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                          <td className="py-1.5">
                            <input
                              type="number"
                              step={0.2}
                              value={h.p2_shot_size_pct}
                              onChange={(e) => updateHour(idx, "p2_shot_size_pct", Number(e.target.value))}
                              className="w-13 rounded border border-input bg-background px-1.5 py-1 text-xs"
                            />
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </CardContent>
              </Card>
            </div>
          )}

          {/* TAB 2: STAGES & ATHENA FORMULAS */}
          {tab === "stages" && (
            <div className="space-y-4">
              {draft.stages.map((st, idx) => (
                <Card key={st.id}>
                  <CardHeader className="pb-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <Badge
                          variant={st.steering_mode === "generative" ? "warning" : "success"}
                          className="capitalize"
                        >
                          {st.steering_mode}
                        </Badge>
                        <Input
                          value={st.name}
                          onChange={(e) => updateStageField(idx, "name", e.target.value)}
                          className="h-8 font-semibold w-64"
                        />
                      </div>
                      <div className="flex items-center gap-2 text-xs">
                        <span>Days</span>
                        <Input
                          type="number"
                          value={st.start_day}
                          onChange={(e) => updateStageField(idx, "start_day", Number(e.target.value))}
                          className="h-8 w-16 tabular-nums"
                        />
                        <span>–</span>
                        <Input
                          type="number"
                          value={st.end_day}
                          onChange={(e) => updateStageField(idx, "end_day", Number(e.target.value))}
                          className="h-8 w-16 tabular-nums"
                        />
                      </div>
                    </div>
                  </CardHeader>
                  <CardContent className="space-y-3">
                    <div className="grid grid-cols-2 sm:grid-cols-4 lg:grid-cols-6 gap-2.5 text-xs">
                      <div>
                        <Label className="text-[11px]">Day Temp (°C)</Label>
                        <Input
                          type="number"
                          step={0.2}
                          value={st.day_temp_c}
                          onChange={(e) => updateStageField(idx, "day_temp_c", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Night Temp (°C)</Label>
                        <Input
                          type="number"
                          step={0.2}
                          value={st.night_temp_c}
                          onChange={(e) => updateStageField(idx, "night_temp_c", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Day RH (%)</Label>
                        <Input
                          type="number"
                          value={st.day_rh_pct}
                          onChange={(e) => updateStageField(idx, "day_rh_pct", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Night RH (%)</Label>
                        <Input
                          type="number"
                          value={st.night_rh_pct}
                          onChange={(e) => updateStageField(idx, "night_rh_pct", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Day CO₂ (ppm)</Label>
                        <Input
                          type="number"
                          step={50}
                          value={st.day_co2_ppm}
                          onChange={(e) => updateStageField(idx, "day_co2_ppm", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Peak PPFD</Label>
                        <Input
                          type="number"
                          step={25}
                          value={st.target_ppfd}
                          onChange={(e) => updateStageField(idx, "target_ppfd", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Feed EC / pH</Label>
                        <div className="flex gap-1 mt-1">
                          <Input
                            type="number"
                            step={0.1}
                            value={st.feed_ec}
                            onChange={(e) => updateStageField(idx, "feed_ec", Number(e.target.value))}
                            className="h-8"
                          />
                          <Input
                            type="number"
                            step={0.1}
                            value={st.feed_ph}
                            onChange={(e) => updateStageField(idx, "feed_ph", Number(e.target.value))}
                            className="h-8"
                          />
                        </div>
                      </div>
                      <div>
                        <Label className="text-[11px]">P1 Target (%)</Label>
                        <Input
                          type="number"
                          value={st.p1_target_vwc}
                          onChange={(e) => updateStageField(idx, "p1_target_vwc", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">P2 Re-water (%)</Label>
                        <Input
                          type="number"
                          value={st.p2_threshold_vwc}
                          onChange={(e) => updateStageField(idx, "p2_threshold_vwc", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Dryback (%)</Label>
                        <Input
                          type="number"
                          value={st.dryback_target_pct}
                          onChange={(e) => updateStageField(idx, "dryback_target_pct", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">Pore EC (mS)</Label>
                        <Input
                          type="number"
                          step={0.2}
                          value={st.pore_ec_target}
                          onChange={(e) => updateStageField(idx, "pore_ec_target", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                      <div>
                        <Label className="text-[11px]">P2 Shot (%)</Label>
                        <Input
                          type="number"
                          step={0.2}
                          value={st.p2_shot_size_pct}
                          onChange={(e) => updateStageField(idx, "p2_shot_size_pct", Number(e.target.value))}
                          className="h-8 mt-1"
                        />
                      </div>
                    </div>
                    <div>
                      <Label className="text-[11px]">Athena Formula & Stage Notes</Label>
                      <Input
                        value={st.athena_formula_note}
                        onChange={(e) => updateStageField(idx, "athena_formula_note", e.target.value)}
                        className="h-8 mt-1 text-xs"
                      />
                    </div>
                  </CardContent>
                </Card>
              ))}

              <div className="flex justify-end">
                <Button onClick={saveEntireRecipe} disabled={saving}>
                  <Save className="h-4 w-4" /> Save All Stage Changes
                </Button>
              </div>
            </div>
          )}

          {/* TAB 3: STRAIN METADATA */}
          {tab === "meta" && (
            <Card>
              <CardHeader>
                <CardTitle className="text-base">Strain Profile & Actions</CardTitle>
              </CardHeader>
              <CardContent className="space-y-4">
                <div className="grid gap-3 sm:grid-cols-2">
                  <div className="space-y-1">
                    <Label>Strain Name</Label>
                    <Input
                      value={draft.strain}
                      onChange={(e) => setDraft({ ...draft, strain: e.target.value })}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>Breeder / Lineage</Label>
                    <Input
                      value={draft.breeder_or_lineage}
                      onChange={(e) => setDraft({ ...draft, breeder_or_lineage: e.target.value })}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>Archetype</Label>
                    <Input
                      value={draft.archetype}
                      onChange={(e) => setDraft({ ...draft, archetype: e.target.value })}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>Athena Nutrient Line</Label>
                    <Input
                      value={draft.athena_line}
                      onChange={(e) => setDraft({ ...draft, athena_line: e.target.value })}
                    />
                  </div>
                  <div className="space-y-1">
                    <Label>Substrate</Label>
                    <select
                      value={draft.substrate}
                      onChange={(e) =>
                        setDraft({ ...draft, substrate: e.target.value as SubstrateProfile })
                      }
                      className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm"
                    >
                      <option value="rockwool">Rockwool</option>
                      <option value="coco">Coco</option>
                      <option value="generic">Generic</option>
                    </select>
                  </div>
                  <div className="space-y-1">
                    <Label>Total Flower Days</Label>
                    <Input
                      type="number"
                      min={28}
                      max={120}
                      value={draft.total_days}
                      onChange={(e) => setDraft({ ...draft, total_days: Number(e.target.value) })}
                    />
                  </div>
                </div>
                <div className="space-y-1">
                  <Label>Description</Label>
                  <Input
                    value={draft.description}
                    onChange={(e) => setDraft({ ...draft, description: e.target.value })}
                  />
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2 pt-2">
                  <div className="flex gap-2">
                    <Button variant="outline" size="sm" onClick={cloneSelected}>
                      <Copy className="h-4 w-4" /> Clone Recipe
                    </Button>
                    {recipes.length > 1 && (
                      <Button variant="destructive" size="sm" onClick={removeSelected}>
                        <Trash2 className="h-4 w-4" /> Delete
                      </Button>
                    )}
                  </div>
                  <Button onClick={saveEntireRecipe} disabled={saving}>
                    <Save className="h-4 w-4" /> Save Metadata
                  </Button>
                </div>
              </CardContent>
            </Card>
          )}
        </div>
      )}

      {/* Confirm Apply Recipe to Room Dialog */}
      <Dialog
        open={applyOpen}
        onOpenChange={setApplyOpen}
        title={`Apply ${draft?.strain ?? "Recipe"} to Room?`}
        description="Loads all stages into the room's Grow Plan, updates active steering targets across every zone, and links the hourly climate controller to this strain."
        footer={
          <>
            <Button variant="outline" onClick={() => setApplyOpen(false)}>
              Cancel
            </Button>
            <Button onClick={confirmApplyToRoom} disabled={saving}>
              <Sparkles className="h-4 w-4" /> Confirm & Apply Recipe
            </Button>
          </>
        }
      >
        <div className="space-y-3">
          <div className="space-y-1">
            <Label>Target Room</Label>
            <select
              value={targetRoomId}
              onChange={(e) => setTargetRoomId(e.target.value)}
              className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm"
            >
              {overview.rooms.map((b) => (
                <option key={b.room.id} value={b.room.id}>
                  {b.room.name} (Day {b.room.grow_day} · {b.zones.length} zones)
                </option>
              ))}
            </select>
          </div>
          <label className="flex items-center gap-2 text-xs text-muted-foreground cursor-pointer">
            <input
              type="checkbox"
              checked={enableClimateFollow}
              onChange={(e) => setEnableClimateFollow(e.target.checked)}
            />
            Enable closed-loop hourly Climate Control (AC PID, Dehus, CO₂, Venting, Dimmer) to follow this strain automatically
          </label>
        </div>
      </Dialog>
    </div>
  );
}
