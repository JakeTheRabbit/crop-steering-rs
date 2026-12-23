import * as React from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { api, type DosingPumpSetupBody } from "@/lib/api";
import type { DosingPump } from "@/lib/types";

/** What a live dose needs and this pump does not have. The controller refuses it for the same reasons. */
export function pumpGaps(p: DosingPump): string[] {
  const gaps: string[] = [];
  if (!p.power_entity) gaps.push("power switch");
  if (!p.start_entity) gaps.push("start button");
  if (!p.volume_entity) gaps.push("volume number");
  if (!p.dosing_entity) gaps.push("dosing sensor");
  if (p.max_ml == null) gaps.push("largest dose");
  const measured = p.calibrated_ml_per_s >= 0.05;
  // A flow number of the pump's own counts only after a catch test was held against it.
  if (!measured && !(p.flow_entity && p.calibrated_at)) gaps.push("flow (calibrate it)");
  else if (p.calibration_max_age_days != null) {
    const days = p.calibrated_at ? (Date.now() - Date.parse(p.calibrated_at)) / 86_400_000 : Infinity;
    if (!(days < p.calibration_max_age_days)) gaps.push("a calibration that is not too old");
  }
  return gaps;
}

type Draft = Record<TextKey | NumberKey, string> & { recipe_role: string; restore_volume: boolean };
type TextKey =
  | "name"
  | "product"
  | "power_entity"
  | "start_entity"
  | "volume_entity"
  | "dosing_entity"
  | "dosing_prefix"
  | "flow_entity"
  | "calibrated_on";
type NumberKey =
  | "max_ml"
  | "max_daily_ml"
  | "calibrated_ml_per_s"
  | "calibration_max_age_days"
  | "target_ml_per_100l"
  | "batch_ml"
  | "stock_remaining_l"
  | "stock_capacity_l";

const ROLES = ["balance", "core", "bloom", "grow", "fade", "cleanse", "ph_up", "ph_down"];

const text = (v: string | number | null | undefined) => (v == null ? "" : String(v));

function draftOf(p: DosingPump | null): Draft {
  return {
    name: text(p?.name),
    product: text(p?.product),
    power_entity: text(p?.power_entity),
    start_entity: text(p?.start_entity),
    volume_entity: text(p?.volume_entity),
    dosing_entity: text(p?.dosing_entity),
    dosing_prefix: text(p?.dosing_prefix),
    flow_entity: text(p?.flow_entity),
    calibrated_on: text(p?.calibrated_at?.slice(0, 10)),
    max_ml: text(p?.max_ml),
    max_daily_ml: text(p?.max_daily_ml),
    // 0 is "never measured", not a flow.
    calibrated_ml_per_s: text(p?.calibrated_ml_per_s || null),
    calibration_max_age_days: text(p?.calibration_max_age_days),
    target_ml_per_100l: text(p?.target_ml_per_100l),
    batch_ml: text(p?.batch_ml),
    stock_remaining_l: text(p?.stock_remaining_l),
    stock_capacity_l: text(p?.stock_capacity_l),
    recipe_role: text(p?.recipe_role),
    restore_volume: p?.restore_volume ?? true,
  };
}

function bodyOf(d: Draft, before: DosingPump | null): DosingPumpSetupBody {
  const id = (v: string) => v.trim() || null;
  const num = (v: string) => (v.trim() === "" ? null : Number(v));
  const sameDay = before?.calibrated_at?.slice(0, 10) === d.calibrated_on;
  return {
    name: d.name.trim(),
    product: d.product.trim(),
    power_entity: id(d.power_entity),
    start_entity: id(d.start_entity),
    volume_entity: id(d.volume_entity),
    dosing_entity: id(d.dosing_entity),
    dosing_prefix: id(d.dosing_prefix),
    flow_entity: id(d.flow_entity),
    max_ml: num(d.max_ml),
    max_daily_ml: num(d.max_daily_ml),
    restore_volume: d.restore_volume,
    calibrated_ml_per_s: num(d.calibrated_ml_per_s),
    calibrated_at: !d.calibrated_on
      ? null
      : sameDay
        ? (before?.calibrated_at ?? null)
        : new Date(`${d.calibrated_on}T00:00:00`).toISOString(),
    calibration_max_age_days: num(d.calibration_max_age_days),
    recipe_role: d.recipe_role || null,
    target_ml_per_100l: num(d.target_ml_per_100l) ?? 0,
    batch_ml: num(d.batch_ml) ?? 0,
    stock_remaining_l: num(d.stock_remaining_l) ?? 0,
    stock_capacity_l: num(d.stock_capacity_l) ?? 0,
  };
}

/** Adds, edits, calibrates and removes one dosing pump. `pump` null: a new one. */
export function DosingPumpDialog({
  roomId,
  pump,
  open,
  onOpenChange,
  onNotify,
  onRefresh,
}: {
  roomId: string;
  pump: DosingPump | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onNotify: (msg: string) => void;
  onRefresh: () => void;
}) {
  const [draft, setDraft] = React.useState<Draft>(() => draftOf(pump));
  const [entities, setEntities] = React.useState<string[]>([]);
  const [catchMl, setCatchMl] = React.useState("");
  const [catchSec, setCatchSec] = React.useState("");
  const [removing, setRemoving] = React.useState(false);
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  React.useEffect(() => {
    if (!open) return;
    setDraft(draftOf(pump));
    setCatchMl("");
    setCatchSec("");
    setRemoving(false);
    setError(null);
    api
      .searchHaEntities("")
      .then((r) => setEntities(r.entities.map((e) => e.entity_id)))
      .catch(() => setEntities([]));
    // The pump object is new on every refresh; the draft must not be.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, pump?.id]);

  async function act(work: () => Promise<string>, close: boolean) {
    setBusy(true);
    setError(null);
    try {
      onNotify(await work());
      onRefresh();
      if (close) onOpenChange(false);
    } catch (e) {
      setError(e instanceof Error ? e.message : "It was not saved");
    } finally {
      setBusy(false);
    }
  }

  const save = () =>
    act(async () => {
      const body = bodyOf(draft, pump);
      const res = pump
        ? await api.updateDosingPump(roomId, pump.id, body)
        : await api.createDosingPump(roomId, body);
      const gaps = pumpGaps(res.pump);
      return gaps.length === 0
        ? `Saved ${res.pump.name}`
        : `Saved ${res.pump.name}. It cannot dose yet, missing: ${gaps.join(", ")}`;
    }, true);

  const calibrate = () =>
    act(async () => {
      const res = await api.calibratePump(roomId, pump!.id, Number(catchMl), Number(catchSec));
      setDraft((d) => ({
        ...d,
        calibrated_ml_per_s: text(res.calibrated_ml_per_s),
        calibrated_on: text((res.pump.calibrated_at ?? new Date().toISOString()).slice(0, 10)),
      }));
      return `${res.pump.name} gives ${res.calibrated_ml_per_s} mL/s`;
    }, false);

  const remove = () =>
    act(async () => {
      await api.removeDosingPump(roomId, pump!.id);
      return `Removed ${pump!.name}`;
    }, true);

  const field = (
    key: TextKey | NumberKey,
    label: string,
    more: React.InputHTMLAttributes<HTMLInputElement> = {},
  ) => (
    <div className="space-y-1">
      <Label htmlFor={`pump-${key}`}>{label}</Label>
      <Input
        id={`pump-${key}`}
        value={draft[key]}
        onChange={(e) => setDraft((d) => ({ ...d, [key]: e.target.value }))}
        {...more}
      />
    </div>
  );
  const entity = (key: TextKey, label: string, placeholder: string) =>
    field(key, label, { list: "ha-entities", placeholder, className: "font-mono text-xs" });
  const amount = (key: NumberKey, label: string) =>
    field(key, label, { type: "number", min: 0, step: "any" });

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={pump ? `Set up ${pump.name}` : "Add a dosing pump"}
      description="Nothing moves when you save. A pump doses only when every part of its setup is there."
    >
      <form
        className="max-h-[70vh] space-y-4 overflow-y-auto pr-1"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <datalist id="ha-entities">
          {entities.map((id) => (
            <option key={id} value={id} />
          ))}
        </datalist>
        <div className="grid gap-3 sm:grid-cols-2">
          {field("name", "Name", { required: true, maxLength: 60 })}
          {field("product", "Product", { maxLength: 60 })}
        </div>

        <div className="grid gap-3 sm:grid-cols-2">
          {entity("power_entity", "Power switch", "switch.")}
          {entity("start_entity", "Start button", "button.")}
          {entity("volume_entity", "Volume to dose, mL", "number.")}
          {entity("dosing_entity", "Sensor that shows it dosing", "binary_sensor. or sensor.")}
          {field("dosing_prefix", "A text sensor then starts with", { placeholder: "Dosing", maxLength: 40 })}
          {entity("flow_entity", "Flow the pump reports (optional)", "number.")}
        </div>

        <div className="grid gap-3 sm:grid-cols-2">
          {amount("max_ml", "Largest single dose, mL")}
          {amount("max_daily_ml", "Most in one day, mL (empty: no limit)")}
          {amount("calibrated_ml_per_s", "Measured flow, mL/s")}
          {field("calibrated_on", "Measured on", { type: "date" })}
          {amount("calibration_max_age_days", "Refuse after this many days (empty: never)")}
          <div className="space-y-1">
            <Label htmlFor="pump-role">Part in the recipe</Label>
            <select
              id="pump-role"
              value={draft.recipe_role}
              onChange={(e) => setDraft((d) => ({ ...d, recipe_role: e.target.value }))}
              className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm"
            >
              <option value="">None</option>
              {ROLES.map((r) => (
                <option key={r} value={r}>
                  {r.startsWith("ph_") ? `pH ${r.slice(3)}` : r[0].toUpperCase() + r.slice(1)}
                </option>
              ))}
            </select>
          </div>
          {amount("target_ml_per_100l", "Recipe, mL per 100 L")}
          {amount("batch_ml", "Dose for a full tank, mL")}
          {amount("stock_remaining_l", "Stock left, L")}
          {amount("stock_capacity_l", "Stock bottle, L")}
        </div>
        <label className="flex items-center justify-between rounded-lg border p-2.5 text-xs">
          <span>Put the volume number back after a dose</span>
          <Switch
            checked={draft.restore_volume}
            onCheckedChange={(v) => setDraft((d) => ({ ...d, restore_volume: v }))}
            aria-label="Put the volume number back"
          />
        </label>

        {pump && (
          <div className="space-y-2 rounded-lg border p-3">
            <p className="text-xs font-medium">Calibrate with a catch test</p>
            <p className="text-[11px] text-muted-foreground">
              Run the pump into a measuring cylinder, then enter what it gave.
            </p>
            <div className="flex flex-wrap items-end gap-2">
              <div className="w-24 space-y-1">
                <Label htmlFor="pump-catch-ml">mL</Label>
                <Input id="pump-catch-ml" type="number" min={0} step="any" value={catchMl} onChange={(e) => setCatchMl(e.target.value)} />
              </div>
              <div className="w-24 space-y-1">
                <Label htmlFor="pump-catch-s">Seconds</Label>
                <Input id="pump-catch-s" type="number" min={2} step="any" value={catchSec} onChange={(e) => setCatchSec(e.target.value)} />
              </div>
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={busy || !(Number(catchMl) > 0) || !(Number(catchSec) >= 2)}
                onClick={calibrate}
              >
                Save flow
              </Button>
            </div>
          </div>
        )}

        {error && <p className="text-xs text-destructive">{error}</p>}
        <div className="flex flex-wrap items-center justify-between gap-2">
          {pump ? (
            <Button
              type="button"
              size="sm"
              variant={removing ? "destructive" : "ghost"}
              disabled={busy}
              onClick={() => (removing ? void remove() : setRemoving(true))}
            >
              {removing ? `Remove ${pump.name}?` : "Remove"}
            </Button>
          ) : (
            <span />
          )}
          <div className="flex gap-2">
            <Button type="button" size="sm" variant="outline" onClick={() => onOpenChange(false)}>
              Cancel
            </Button>
            <Button type="submit" size="sm" disabled={busy || !draft.name.trim()}>
              Save
            </Button>
          </div>
        </div>
      </form>
    </Dialog>
  );
}

/** Says what a pump still needs before it can dose. */
export function PumpSetupBadge({ pump }: { pump: DosingPump }) {
  const gaps = pumpGaps(pump);
  if (gaps.length === 0) return null;
  return (
    <div className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
      <Badge variant="warning">Not set up</Badge>
      <span>Missing: {gaps.join(", ")}</span>
    </div>
  );
}
